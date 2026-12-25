// Session protection inside the pre-tool and post-tool hooks (and any other caller of the guard):
// the tool call is normalized into a typed operation, the lease that applies is brought up to date,
// and the protection layer adds its decision on top of the guard's. It only tightens: it can turn
// ALLOW into REQUIRE_APPROVAL or DENY, never the reverse, except that an owner's approval bound to
// this exact operation (session, generation, inputs, pre-state, policy) lets a REQUIRE_APPROVAL
// through once. Repositories without a protection policy are untouched. In observe mode the
// decision is recorded as "would deny" and Crane's existing restrictions still apply.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::evidence::Recorder;
use super::model::{in_scope, Gate, Lease, Mode, Opaque, Operation, Resource, Restriction};
use super::session::{self, file_digest, Leases};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::hooks::action::{AgentAction, Operation as ToolOperation};
use crate::platform::files::{write_atomic, Lock};
use crate::platform::{actor, now_unix};
use crate::telemetry::model::Decision;
use crate::trust::crypto::digest;
use crate::trust::require_human;

/** Environment variable an isolated worker runs with (set by 'crane session run') */
pub(crate) const WORKER_ENV: &str = "CRANE_WORKER";

/** What the protection layer decided for one tool call
 * Fields
    - operation: Operation - the typed operation
    - restriction: Option<Restriction> - enforced tightening (None: nothing to add)
    - would: Option<Restriction> - observe mode: what would have been denied
    - mode: Option<Mode> - the mode that applied (None: no lease and no policy minimum)
    - notes: Vec<String> - policy changes and other context for the record
*/
#[derive(Debug, Clone)]
pub(crate) struct Outcome {
    pub(crate) operation: Operation,
    pub(crate) restriction: Option<Restriction>,
    pub(crate) would: Option<Restriction>,
    pub(crate) mode: Option<Mode>,
    pub(crate) notes: Vec<String>,
}

/** A pre-tool decision kept for the post-tool hook and for reconciliation
 * Fields
    - op: String - operation ID
    - call: String - the provider's tool call ID
    - tool: String - tool name
    - effect: String - effect class
    - resources: Vec<Resource> - what it named
    - decision: Decision - final authorization
    - generation: u64 - lease generation
    - at: u64 - Unix seconds
    - execution: Option<String> - SUCCESS, FAILURE, PARTIAL, UNKNOWN (None until observed; never
      set for an operation that was not allowed, which has no execution outcome)
    - observed_at: Option<u64> - when the post-tool hook arrived
    - proposed: BTreeMap<String, String> - expected content digest per written file, when known
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OpRecord {
    pub(crate) op: String,
    pub(crate) call: String,
    pub(crate) tool: String,
    pub(crate) effect: String,
    pub(crate) resources: Vec<Resource>,
    pub(crate) decision: Decision,
    pub(crate) generation: u64,
    pub(crate) at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) execution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) observed_at: Option<u64>,
    #[serde(default)]
    pub(crate) proposed: BTreeMap<String, String>,
}

/** Whether a shell command can be soundly evaluated as one simple command. Anything that chains,
 * pipes, substitutes, redirects, backgrounds, or hands code to an interpreter is opaque: its real
 * effect is not what its text says
 * Input
    - command: &str - shell line
 * Output
    - bool - true when opaque
*/
pub(crate) fn opaque(command: &str) -> bool {
    const OPERATORS: &[&str] = &[";", "&&", "||", "|", "`", "$(", ">", "<", "&", "\n", "<<"];
    const INTERPRETERS: &[&str] = &[
        "sh",
        "bash",
        "zsh",
        "dash",
        "fish",
        "pwsh",
        "powershell",
        "cmd",
        "eval",
        "exec",
        "source",
        ".",
        "python",
        "python3",
        "node",
        "perl",
        "ruby",
        "php",
        "xargs",
        "env",
        "sudo",
        "su",
        "nohup",
        "timeout",
        "watch",
        "find",
    ];
    if OPERATORS.iter().any(|operator| command.contains(operator)) {
        return true;
    }
    let words = crate::hooks::shell::words(command);
    let Some(first) = words.first() else {
        return true;
    };
    let program = first
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(first)
        .trim_end_matches(".exe");
    INTERPRETERS.contains(&program)
        || program.ends_with(".sh")
        || program.ends_with(".ps1")
        || program.contains('=')
}

/** The effect class of a tool call
 * Input
    - action: &AgentAction - tool call
 * Output
    - &'static str
*/
fn effect(action: &AgentAction) -> &'static str {
    match action.operation {
        ToolOperation::Read => "read",
        ToolOperation::Write => "write",
        ToolOperation::Execute => "execute",
        ToolOperation::Other => "other",
    }
}

/** Normalize a tool call into a typed operation
 * Input
    - workspace: &Workspace - repository
    - lease: Option<&Lease> - the lease that applies
    - agent: &str - adapter
    - action: &AgentAction - tool call
    - relative: &dyn Fn(&str) -> Option<String> - the guard's path resolution (canonical,
      repository-relative; None outside the repository)
    - network: &[String] - destinations the guard inferred
 * Output
    - Operation
*/
pub(crate) fn normalize(
    workspace: &Workspace,
    lease: Option<&Lease>,
    agent: &str,
    action: &AgentAction,
    relative: &dyn Fn(&str) -> Option<String>,
    network: &[String],
) -> Operation {
    let mut resources = Vec::new();
    let mut file = |raw: &str| {
        let path =
            relative(raw).unwrap_or_else(|| format!("outside:{}", file_digest(raw.as_bytes())));
        let before = (!path.starts_with("outside:")).then(|| {
            fs::read(workspace.root.join(&path))
                .map_or_else(|_| "missing".to_string(), |bytes| file_digest(&bytes))
        });
        resources.push(Resource {
            path,
            kind: "file".into(),
            before,
        });
    };
    for change in &action.files {
        file(&change.path);
    }
    for read in &action.reads {
        if read.contains("://") {
            continue;
        }
        file(read);
    }
    for host in network {
        resources.push(Resource {
            path: host.clone(),
            kind: "network".into(),
            before: None,
        });
    }
    if let Some(command) = &action.command {
        resources.push(Resource {
            path: format!("command:{}", file_digest(command.as_bytes())),
            kind: "command".into(),
            before: None,
        });
    }
    resources.sort();
    resources.dedup();
    let prestate = digest(
        "protection/prestate/v1",
        &[serde_json::to_string(&resources)
            .unwrap_or_default()
            .as_bytes()],
    )[..32]
        .to_string();
    let (session, generation) = lease.map_or((String::new(), 0), |lease| {
        (lease.id.clone(), lease.generation)
    });
    let id = format!(
        "op_{}",
        &digest(
            "protection/operation/v1",
            &[
                session.as_bytes(),
                &generation.to_be_bytes(),
                action.tool.as_bytes(),
                action.digest.as_bytes(),
                prestate.as_bytes()
            ]
        )[..20]
    );
    Operation {
        id,
        session,
        generation,
        agent: agent.into(),
        tool: action.tool.clone(),
        effect: effect(action).into(),
        resources,
        inputs_digest: action.digest[..action.digest.len().min(32)].to_string(),
        prestate_digest: prestate,
        opaque: action.command.as_deref().is_some_and(opaque),
    }
}

/** A restriction
 * Input
    - decision: Decision - DENY or REQUIRE_APPROVAL
    - rule: &'static str - reason code
    - reason: String - one line
    - next: String - what to do next
 * Output
    - Restriction
*/
fn restriction(
    decision: Decision,
    rule: &'static str,
    reason: String,
    next: String,
) -> Restriction {
    Restriction {
        decision,
        rule,
        reason,
        next,
        owner_approval: decision == Decision::RequireApproval,
    }
}

/** Decide a tool call under session protection
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
    - agent: &str - adapter
    - action: &AgentAction - tool call
    - guard_decision: Decision - what the guard decided
    - relative: &dyn Fn(&str) -> Option<String> - path resolution
    - network: &[String] - destinations the guard inferred
 * Output
    - Option<Outcome> - None when the repository has not enabled session protection
*/
#[allow(clippy::too_many_arguments)]
pub(crate) fn decide(
    workspace: &Workspace,
    state: &State,
    agent: &str,
    action: &AgentAction,
    guard_decision: Decision,
    relative: &dyn Fn(&str) -> Option<String>,
    network: &[String],
) -> Option<Outcome> {
    state.protection.as_ref()?;
    let read_only = action.operation == ToolOperation::Read && network.is_empty();
    let found_lease = session::for_agent(workspace, agent);
    let lease_error = found_lease.as_ref().err().cloned();
    let lease = found_lease.unwrap_or(None);
    let operation = normalize(workspace, lease.as_ref(), agent, action, relative, network);
    let mut outcome = Outcome {
        operation,
        restriction: None,
        would: None,
        mode: None,
        notes: Vec::new(),
    };
    let deny = |rule: &'static str, reason: String, next: &str| {
        restriction(Decision::Deny, rule, reason, next.into())
    };
    // The policy itself: unverifiable or retired policies stop every change
    let policy = match session::active_policy(workspace, state) {
        Ok(Some((_, version))) => version.policy,
        Ok(None) => return None,
        Err(error) => {
            let (code, message) = split(&error);
            if !read_only {
                outcome.restriction = Some(deny(code_static(code), message, "an owner restores or re-approves the policy ('crane validate', 'crane session policy approve')"));
            }
            return Some(record(workspace, state, outcome, None));
        }
    };
    if let Some(error) = lease_error {
        // A lease that cannot be read or trusted stops changes; it is never treated as no session
        outcome.mode = Some(policy.minimum_mode);
        if !read_only {
            let (code, message) = split(&error);
            outcome.restriction = Some(deny(
                code_static(code),
                message,
                "a person revokes it and starts a new session ('crane session status')",
            ));
        }
        return Some(record(workspace, state, outcome, None));
    }
    let Some(lease) = lease else {
        outcome.mode = Some(policy.minimum_mode);
        if !read_only {
            let refusal = deny(
                "SESSION_REQUIRED",
                format!(
                    "this repository requires a protected session ({} at least) for changes",
                    policy.minimum_mode.name()
                ),
                &format!(
                    "a person starts one: crane session start --agent {agent} --task TASK --ttl 2h"
                ),
            );
            if policy.minimum_mode == Mode::Observe {
                outcome.would = Some(refusal);
            } else {
                outcome.restriction = Some(refusal);
            }
        }
        return Some(record(workspace, state, outcome, None));
    };
    let effective = match session::effective(workspace, state, lease.clone()) {
        Ok(effective) => effective,
        Err(error) => {
            let (code, message) = split(&error);
            outcome.mode = Some(lease.mode);
            let paused_read = code == "SESSION_PAUSED" && read_only;
            if !paused_read {
                let refusal = deny(
                    code_static(code),
                    message,
                    "a person starts or resumes a session ('crane session status')",
                );
                if lease.mode == Mode::Observe {
                    outcome.would = Some(refusal);
                } else {
                    outcome.restriction = Some(refusal);
                }
            }
            return Some(record(workspace, state, outcome, Some(&lease)));
        }
    };
    outcome.mode = Some(effective.lease.mode);
    outcome.notes = effective.notes.clone();
    let lease = &effective.lease;
    let policy = &effective.policy;
    let in_worker = std::env::var(WORKER_ENV).is_ok_and(|value| !value.is_empty());
    let mut found: Option<Restriction> = None;
    let mut tighten = |candidate: Restriction| {
        let stronger = match (&found, candidate.decision) {
            (None, _) => true,
            (Some(current), Decision::Deny) => current.decision != Decision::Deny,
            _ => false,
        };
        if stronger {
            found = Some(candidate);
        }
    };
    let op = &outcome.operation;
    if !read_only {
        if lease.mode == Mode::Isolated && !in_worker {
            tighten(deny(
                "ISOLATION_REQUIRED",
                "this session is isolated: changes happen only inside its worker".into(),
                &format!(
                    "run the agent with: crane session run {} -- COMMAND",
                    lease.id
                ),
            ));
        }
        if op.effect != "other" && !lease.effects.iter().any(|allowed| allowed == &op.effect) {
            tighten(deny(
                "EFFECT_NOT_ALLOWED",
                format!(
                    "the session allows {} operations, not {}",
                    lease.effects.join(", "),
                    op.effect
                ),
                "a person starts a session that allows it",
            ));
        }
        if op.effect == "other" {
            match policy.unknown_tools {
                Gate::Deny => tighten(deny(
                    "UNKNOWN_TOOL",
                    format!(
                        "{} has no known effect, and the policy denies such tools",
                        op.tool
                    ),
                    "use a known tool, or an owner changes the policy",
                )),
                Gate::Approval => tighten(restriction(
                    Decision::RequireApproval,
                    "UNKNOWN_TOOL",
                    format!("{} has no known effect", op.tool),
                    format!("an owner approves it: crane session approve {}", op.id),
                )),
                Gate::Allow => {}
            }
        }
        for resource in op
            .resources
            .iter()
            .filter(|resource| resource.kind == "file")
        {
            if op.effect == "write"
                && (resource.path.starts_with("outside:")
                    || !in_scope(&lease.write_scopes, &resource.path))
            {
                tighten(deny(
                    "OUT_OF_TASK_SCOPE",
                    format!(
                        "{} is outside the task's write scope ({})",
                        resource.path,
                        lease.write_scopes.join(", ")
                    ),
                    "stay inside the task's files, or a person starts a session with a wider scope",
                ));
            }
        }
        for host in network
            .iter()
            .filter(|host| !lease.network.iter().any(|allowed| allowed == *host))
        {
            tighten(deny(
                "NETWORK_NOT_ALLOWED",
                format!("{host} is not a destination this session may reach"),
                "a person starts a session that lists it, within the policy",
            ));
        }
        if op.effect == "execute" {
            if op.opaque {
                match policy.opaque {
                    Opaque::Deny => tighten(deny("OPAQUE_COMMAND", "a compound or opaque command cannot be soundly evaluated, and the policy denies it".into(), "split it into simple commands")),
                    Opaque::Isolate if !in_worker => tighten(deny("OPAQUE_COMMAND", "a compound or opaque command cannot be soundly evaluated; it may run only in an isolated worker".into(), "split it into simple commands, or run the agent in an isolated session")),
                    Opaque::Isolate => {}
                }
            } else {
                match policy.execute {
                    Gate::Deny => tighten(deny(
                        "EXECUTE_NOT_ALLOWED",
                        "the policy denies shell commands".into(),
                        "an owner changes the policy",
                    )),
                    Gate::Approval if !in_worker => tighten(restriction(
                        Decision::RequireApproval,
                        "EXECUTE_APPROVAL",
                        "shell commands need an owner's approval of the exact command".into(),
                        format!("an owner approves it: crane session approve {}", op.id),
                    )),
                    _ => {}
                }
            }
        }
        if lease.operations_used >= lease.operations_max {
            tighten(deny(
                "BUDGET_EXHAUSTED",
                format!("the session used its {} operations", lease.operations_max),
                "a person starts a new session",
            ));
        }
        if guard_decision == Decision::RequireApproval && lease.mode != Mode::Observe {
            // Under a protected session an approval goes through Crane's owner flow, never the
            // agent's own prompt
            tighten(restriction(
                Decision::RequireApproval,
                "OWNER_APPROVAL",
                "the guard requires a person's approval".into(),
                format!("an owner approves it: crane session approve {}", op.id),
            ));
        }
    }
    // An owner's approval bound to this exact operation lets a REQUIRE_APPROVAL through, once
    if found
        .as_ref()
        .is_some_and(|found| found.decision == Decision::RequireApproval)
    {
        match approval_for(workspace, lease, op, &effective.version.policy_version) {
            Ok(true) => found = None,
            Ok(false) => pending(
                workspace,
                lease,
                op,
                &effective.version.policy_version,
                action,
            ),
            Err(refusal) => {
                // A used, expired, or differently-argued approval does not cover this call; the
                // owner can decide on it anew (a denial stays a denial)
                if refusal.rule != "APPROVAL_DENIED" {
                    pending(
                        workspace,
                        lease,
                        op,
                        &effective.version.policy_version,
                        action,
                    );
                }
                found = Some(refusal);
            }
        }
    }
    if lease.mode == Mode::Observe {
        outcome.would = found;
    } else {
        outcome.restriction = found;
    }
    Some(record(workspace, state, outcome, Some(lease)))
}

/** Split "CODE: message"
 * Input
    - error: &str - text
 * Output
    - (&str, String)
*/
fn split(error: &str) -> (&str, String) {
    match error.split_once(": ") {
        Some((code, message)) if code.chars().all(|c| c.is_ascii_uppercase() || c == '_') => {
            (code, message.to_string())
        }
        _ => ("PROTECTION_ERROR", error.to_string()),
    }
}

/** Map a reason code to a static string (reason codes are a closed set)
 * Input
    - code: &str - code
 * Output
    - &'static str
*/
fn code_static(code: &str) -> &'static str {
    const CODES: &[&str] = &[
        "SESSION_PAUSED",
        "SESSION_REVOKED",
        "SESSION_EXPIRED",
        "SESSION_REPLACED",
        "SESSION_CLOSED",
        "SESSION_UNKNOWN",
        "LEASE_TAMPERED",
        "POLICY_RETIRED",
        "POLICY_UNVERIFIED",
        "MODE_BELOW_MINIMUM",
        "AGENT_NOT_ALLOWED",
        "STORE_MALFORMED",
    ];
    CODES
        .iter()
        .copied()
        .find(|known| *known == code)
        .unwrap_or("PROTECTION_ERROR")
}

/** Record the decision as evidence and keep the operation for the post-tool hook. With mandatory
 * evidence, a protected action that cannot be recorded durably is denied
 * Input
    - workspace: &Workspace - repository
    - state: &State - state
    - outcome: Outcome - decision
    - lease: Option<&Lease> - lease
 * Output
    - Outcome
*/
fn record(
    workspace: &Workspace,
    state: &State,
    mut outcome: Outcome,
    lease: Option<&Lease>,
) -> Outcome {
    let Ok(dir) = session::dir(workspace) else {
        return outcome;
    };
    let mandatory = session::active_policy(workspace, state)
        .ok()
        .flatten()
        .is_none_or(|(_, version)| version.policy.evidence == "mandatory");
    let decision = outcome
        .restriction
        .as_ref()
        .map_or(Decision::Allow, |found| found.decision);
    let op = &outcome.operation;
    let detail = json!({
        "session": op.session, "generation": op.generation, "op": op.id, "agent": op.agent, "tool": op.tool, "effect": op.effect,
        "resources": op.resources, "inputs": op.inputs_digest, "prestate": op.prestate_digest, "opaque": op.opaque,
        "authorization": decision, "mode": outcome.mode,
        "rule": outcome.restriction.as_ref().map(|found| found.rule),
        "next": outcome.restriction.as_ref().or(outcome.would.as_ref()).map(|found| found.next.clone()),
        "would": outcome.would.as_ref().map(|found| json!({"decision": found.decision, "rule": found.rule})),
        "notes": outcome.notes,
    });
    let written = Recorder::open(&dir).record(&op.agent, "operation.decided", detail);
    if let Err(error) = written {
        if mandatory && decision == Decision::Allow && op.effect != "read" {
            outcome.restriction = Some(restriction(
                Decision::Deny,
                "EVIDENCE_UNAVAILABLE",
                format!("evidence is mandatory and could not be recorded ({error})"),
                "fix the trust directory, then retry".into(),
            ));
        }
    }
    if let Some(lease) = lease {
        let allowed = outcome.restriction.is_none();
        if allowed && op.effect != "read" {
            let _ = Leases::open(workspace).and_then(|leases| {
                leases.update(&lease.id, |lease, _| {
                    lease.operations_used += 1;
                    Ok(())
                })
            });
        }
    }
    outcome
}

/** Keep the operation of a tool call so the post-tool hook can attach its execution outcome
 * Input
    - workspace: &Workspace - repository
    - outcome: &Outcome - the decision
    - final_decision: Decision - what the hook answered
    - proposed: BTreeMap<String, String> - expected content digests
 * Output
    - Result<(), String>
*/
pub(crate) fn remember(
    workspace: &Workspace,
    outcome: &Outcome,
    call: &str,
    final_decision: Decision,
    proposed: BTreeMap<String, String>,
) -> Result<(), String> {
    if outcome.operation.session.is_empty() {
        return Ok(());
    }
    let dir = session::dir(workspace)?;
    let op = &outcome.operation;
    update_ops(&dir, &op.session, |ops| {
        ops.insert(
            call.to_string(),
            OpRecord {
                op: op.id.clone(),
                call: call.into(),
                tool: op.tool.clone(),
                effect: op.effect.clone(),
                resources: op.resources.clone(),
                decision: final_decision,
                generation: op.generation,
                at: now_unix(),
                execution: None,
                observed_at: None,
                proposed,
            },
        );
    })
}

/** Change the operation records of a session under a lock
 * Input
    - dir: &Path - protection directory
    - session: &str - lease
    - change: impl FnOnce(&mut BTreeMap<String, OpRecord>) - the change
 * Output
    - Result<(), String>
*/
pub(crate) fn update_ops(
    dir: &Path,
    session: &str,
    change: impl FnOnce(&mut BTreeMap<String, OpRecord>),
) -> Result<(), String> {
    let _lock = Lock::acquire(&dir.join("ops.lock"))?;
    let mut ops = ops(dir, session);
    change(&mut ops);
    let path = dir.join("ops").join(format!("{session}.json"));
    write_atomic(
        &path,
        serde_json::to_string_pretty(&ops)
            .map_err(|error| error.to_string())?
            .as_bytes(),
    )
}

/** The operation records of a session, by tool call
 * Input
    - dir: &Path - protection directory
    - session: &str - lease
 * Output
    - BTreeMap<String, OpRecord>
*/
pub(crate) fn ops(dir: &Path, session: &str) -> BTreeMap<String, OpRecord> {
    fs::read_to_string(dir.join("ops").join(format!("{session}.json")))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/** The post-tool hook: attach the execution outcome, compare the actual effect with the proposed
 * one, and record it
 * Input
    - workspace: &Workspace - repository
    - agent: &str - adapter
    - failed: Option<bool> - the tool reported a failure (None: not said)
 * Output
    - Result<Option<Value>, String> - what was observed (None when no protected operation matches)
*/
pub(crate) fn observe(
    workspace: &Workspace,
    agent: &str,
    call: &str,
    failed: Option<bool>,
) -> Result<Option<Value>, String> {
    let Some(lease) = session::for_agent(workspace, agent)? else {
        return Ok(None);
    };
    let dir = session::dir(workspace)?;
    let Some(record) = ops(&dir, &lease.id).get(call).cloned() else {
        return Ok(None);
    };
    if record.decision != Decision::Allow {
        // A denied operation was never attempted: it has no execution outcome
        return Ok(None);
    }
    let execution = match failed {
        Some(true) => "FAILURE",
        Some(false) => "SUCCESS",
        None => "UNKNOWN",
    };
    let mut mismatched = Vec::new();
    for (path, expected) in &record.proposed {
        let actual = fs::read(workspace.root.join(path))
            .map_or_else(|_| "missing".to_string(), |bytes| file_digest(&bytes));
        if &actual != expected {
            mismatched.push(path.clone());
        }
    }
    let assessment = if mismatched.is_empty() {
        "COMPLIANT"
    } else {
        "SUSPICIOUS"
    };
    update_ops(&dir, &lease.id, |ops| {
        if let Some(record) = ops.get_mut(call) {
            record.execution = Some(execution.into());
            record.observed_at = Some(now_unix());
        }
    })?;
    let detail = json!({"session": lease.id, "generation": record.generation, "op": record.op, "execution": execution,
        "assessment": assessment, "effect_mismatch": mismatched, "key": format!("observe:{}:{call}", lease.id)});
    if Recorder::open(&dir)
        .record(agent, "operation.observed", detail.clone())
        .is_err()
    {
        // Dispatched but not durably recorded: the outcome stays uncertain until reconciled
        let _ = Leases::open(workspace).and_then(|leases| {
            leases.update(&lease.id, |lease, _| {
                if !lease.reconcile.contains(&record.op) {
                    lease.reconcile.push(record.op.clone());
                }
                Ok(())
            })
        });
    }
    Ok(Some(detail))
}

/** A pending approval request, written when an operation waits for an owner
 * Input
    - workspace: &Workspace - repository
    - lease: &Lease - lease
    - op: &Operation - operation
    - policy_version: &str - policy
    - action: &AgentAction - tool call (only a redacted summary is kept)
 * Output
    - None
*/
fn pending(
    workspace: &Workspace,
    lease: &Lease,
    op: &Operation,
    policy_version: &str,
    action: &AgentAction,
) {
    let Ok(dir) = session::dir(workspace) else {
        return;
    };
    let summary = action
        .command
        .as_deref()
        .map(|command| {
            crate::telemetry::redact::redact(&command.chars().take(200).collect::<String>()).0
        })
        .unwrap_or_else(|| {
            op.resources
                .iter()
                .map(|resource| resource.path.clone())
                .collect::<Vec<_>>()
                .join(", ")
        });
    let value = json!({
        "op": op.id, "session": lease.id, "generation": lease.generation, "agent": op.agent, "tool": op.tool, "effect": op.effect,
        "resources": op.resources, "inputs": op.inputs_digest, "prestate": op.prestate_digest, "policy_version": policy_version,
        "summary": summary, "requested_at": now_unix(),
    });
    let path = dir
        .join("approvals")
        .join("pending")
        .join(format!("{}.json", op.id));
    if !path.exists() {
        let _ = write_atomic(
            &path,
            serde_json::to_string_pretty(&value)
                .unwrap_or_default()
                .as_bytes(),
        );
        let _ = Recorder::open(&dir).record(&op.agent, "operation.approval_requested", json!({"session": lease.id, "generation": lease.generation, "op": op.id, "key": format!("ask:{}", op.id)}));
    }
}

/** Whether an owner approved this exact operation; consumes the approval
 * Input
    - workspace: &Workspace - repository
    - lease: &Lease - lease
    - op: &Operation - operation
    - policy_version: &str - the policy that applies now
 * Output
    - Result<bool, Restriction> - Ok(true): approved (now used); Ok(false): no approval yet;
      Err: refused (denied, used, expired, or changed)
*/
fn approval_for(
    workspace: &Workspace,
    lease: &Lease,
    op: &Operation,
    policy_version: &str,
) -> Result<bool, Restriction> {
    let Ok(dir) = session::dir(workspace) else {
        return Ok(false);
    };
    let deny = |rule: &'static str, reason: String| {
        restriction(
            Decision::Deny,
            rule,
            reason,
            format!("ask an owner again: crane session approve {}", op.id),
        )
    };
    let path = dir.join("approvals").join(format!("{}.json", op.id));
    let Ok(text) = fs::read_to_string(&path) else {
        // An approval of the same tool on the same files with other arguments is not this one
        let changed = fs::read_dir(dir.join("approvals"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                fs::read_to_string(entry.path())
                    .ok()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            })
            .any(|approval| {
                approval["session"] == json!(lease.id)
                    && approval["tool"] == json!(op.tool)
                    && approval["used"] == false
                    && approval["resources"].as_array().is_some_and(|resources| {
                        let paths = |items: &Vec<Value>| {
                            items
                                .iter()
                                .filter(|item| item["kind"] == "file")
                                .filter_map(|item| item["path"].as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                        };
                        let mine = op
                            .resources
                            .iter()
                            .filter(|resource| resource.kind == "file")
                            .map(|resource| resource.path.clone())
                            .collect::<Vec<_>>();
                        paths(resources) == mine && approval["inputs"] != json!(op.inputs_digest)
                    })
            });
        if changed {
            return Err(deny("APPROVAL_ARGUMENTS_CHANGED", "an approval exists for this tool and these files, but with other arguments; it does not cover this call".into()));
        }
        return Ok(false);
    };
    let approval: Value = serde_json::from_str(&text).map_err(|_| {
        deny(
            "APPROVAL_INVALID",
            "the approval record is malformed".into(),
        )
    })?;
    if approval["decision"] == "deny" {
        return Err(restriction(
            Decision::Deny,
            "APPROVAL_DENIED",
            format!(
                "an owner denied {}: {}",
                op.id,
                approval["reason"].as_str().unwrap_or("")
            ),
            "do something else".into(),
        ));
    }
    if approval["used"] == true {
        return Err(deny(
            "APPROVAL_USED",
            format!(
                "the approval of {} was already used; approvals are single-use",
                op.id
            ),
        ));
    }
    if approval["expires_at"]
        .as_u64()
        .is_some_and(|expires| now_unix() >= expires)
    {
        return Err(deny(
            "APPROVAL_EXPIRED",
            format!("the approval of {} expired", op.id),
        ));
    }
    let bound = approval["session"] == json!(lease.id)
        && approval["generation"] == json!(lease.generation)
        && approval["inputs"] == json!(op.inputs_digest)
        && approval["prestate"] == json!(op.prestate_digest)
        && approval["policy_version"] == json!(policy_version);
    if !bound {
        return Err(deny(
            "APPROVAL_MISMATCH",
            "the approval was for another session generation, input, file state, or policy".into(),
        ));
    }
    let mut used = approval.clone();
    used["used"] = json!(true);
    used["used_at"] = json!(now_unix());
    let _ = write_atomic(
        &path,
        serde_json::to_string_pretty(&used)
            .unwrap_or_default()
            .as_bytes(),
    );
    let _ = Recorder::open(&dir).record(
        &op.agent,
        "operation.approval_used",
        json!({"session": lease.id, "generation": lease.generation, "op": op.id}),
    );
    Ok(true)
}

/** An owner approves or denies a pending operation (a person, never an agent; never the agent's own
 * prompt). The approval is bound to the exact operation and expires
 * Input
    - workspace: &Workspace - repository
    - op: &str - op_...
    - approve: bool - approve (true) or deny
    - reason: &str - why
 * Output
    - Result<Value, String> - the approval
*/
pub(crate) fn approve(
    workspace: &Workspace,
    op: &str,
    approve: bool,
    reason: &str,
) -> Result<Value, String> {
    require_human(if approve {
        "crane session approve"
    } else {
        "crane session deny"
    })?;
    if reason.trim().is_empty() {
        return Err("REASON_REQUIRED: give --reason TEXT".into());
    }
    if !op.starts_with("op_") || op.contains(['/', '\\', '.']) {
        return Err(format!("OPERATION_UNKNOWN: '{op}' is not an operation ID"));
    }
    let dir = session::dir(workspace)?;
    let pending_path = dir
        .join("approvals")
        .join("pending")
        .join(format!("{op}.json"));
    let request: Value = fs::read_to_string(&pending_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .ok_or_else(|| format!("OPERATION_UNKNOWN: no pending operation {op}"))?;
    let lease = Leases::open(workspace)?.get(request["session"].as_str().unwrap_or_default())?;
    let state = State::load(workspace)?;
    let effective = session::effective(workspace, &state, lease)?;
    if request["generation"] != json!(effective.lease.generation) {
        return Err(format!(
            "STALE_GENERATION: {op} was requested under generation {} but the session is at {}",
            request["generation"], effective.lease.generation
        ));
    }
    let minutes = effective.policy.approval_minutes;
    let mut approval = request.clone();
    approval["decision"] = json!(if approve { "approve" } else { "deny" });
    approval["approver"] = json!(actor());
    approval["approved_at"] = json!(now_unix());
    approval["expires_at"] = json!(now_unix() + minutes * 60);
    approval["used"] = json!(false);
    approval["reason"] = json!(reason);
    let path = dir.join("approvals").join(format!("{op}.json"));
    write_atomic(
        &path,
        serde_json::to_string_pretty(&approval)
            .map_err(|error| error.to_string())?
            .as_bytes(),
    )?;
    let _ = fs::remove_file(&pending_path);
    Recorder::open(&dir).record(&actor(), if approve { "operation.approved" } else { "operation.denied" },
        json!({"session": request["session"], "generation": request["generation"], "op": op, "reason": reason, "expires_at": approval["expires_at"]}))?;
    Ok(approval)
}

/** Pending approval requests of a session (or all)
 * Input
    - workspace: &Workspace - repository
 * Output
    - Vec<Value>
*/
pub(crate) fn pending_list(workspace: &Workspace) -> Vec<Value> {
    let Ok(dir) = session::dir(workspace) else {
        return Vec::new();
    };
    let mut items = fs::read_dir(dir.join("approvals").join("pending"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| fs::read_to_string(entry.path()).ok())
        .filter_map(|text| serde_json::from_str::<Value>(&text).ok())
        .collect::<Vec<_>>();
    items.sort_by(|a, b| {
        a["requested_at"]
            .as_u64()
            .cmp(&b["requested_at"].as_u64())
            .then(a["op"].as_str().cmp(&b["op"].as_str()))
    });
    items
}
