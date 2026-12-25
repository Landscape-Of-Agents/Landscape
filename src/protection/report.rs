// The protection status every surface shows: the policy, the session, the six-layer coverage
// table (each row with its state, a one-line reason, and the fix), blocked actions grouped by rule
// without hiding any event, pending approvals, quarantined patches, isolation health, and the
// evidence check. The CLI prints it, the editor's Session protection view and status item read its
// JSON, and the status upload carries it to DataSea.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::evidence::Recorder;
use super::hook::{ops, pending_list};
use super::model::{LeaseState, Mode, SCHEMA};
use super::session::{self, Leases};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::telemetry::model::Decision;

/** One row of the coverage table
 * Input
    - layer: u8 - 1 to 6
    - name: &str - layer name
    - status: &str - active, observing, degraded, blocked, off, missing, unavailable, not_run
    - reason: String - one line
    - fix: &str - what to do ("" when nothing)
 * Output
    - Value
*/
fn row(layer: u8, name: &str, status: &str, reason: String, fix: &str) -> Value {
    json!({"layer": layer, "name": name, "status": status, "reason": reason, "fix": fix})
}

/** A duration in words
 * Input
    - seconds: u64 - seconds
 * Output
    - String
*/
fn words(seconds: u64) -> String {
    if seconds >= 3600 {
        format!("{}h {}m", seconds / 3600, (seconds % 3600) / 60)
    } else if seconds >= 60 {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

/** The protection status of a repository on this machine
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
    - id: Option<&str> - the session to show (None: the newest session of this worktree that has
      not ended, else the newest)
 * Output
    - Value
*/
pub(crate) fn status(workspace: &Workspace, state: &State, id: Option<&str>) -> Value {
    let Ok(dir) = session::dir(workspace) else {
        return json!({"schema": SCHEMA, "enabled": false, "reason": "the trust directory is unavailable"});
    };
    let policy = session::active_policy(workspace, state);
    let enabled = state.protection.is_some();
    let policy_view = match &policy {
        Ok(Some((store, version))) => {
            json!({"state": "active", "policy_version": version.policy_version, "version": version.version,
            "minimum_mode": version.policy.minimum_mode, "evidence": version.policy.evidence, "versions": store.versions.len(),
            "approved_by": version.approved_by, "approved_at": version.approved_at})
        }
        Ok(None) => json!({"state": "not_enabled"}),
        Err(error) => json!({"state": "blocked", "reason": error}),
    };
    let leases = Leases::open(workspace).ok();
    let all = leases.as_ref().map(Leases::list).unwrap_or_default();
    let here = session::worktree(workspace);
    let lease = match id {
        Some(id) => leases.as_ref().and_then(|leases| leases.get(id).ok()),
        None => all
            .iter()
            .find(|lease| lease.worktree == here && !lease.state.ended())
            .or_else(|| all.iter().find(|lease| lease.worktree == here))
            .cloned(),
    };
    let recorder = Recorder::open(&dir);
    let verification = recorder.verify();
    let health = super::sandbox::health(&dir);
    let mut coverage = Vec::new();
    // 1. Session administration
    let effective = lease
        .as_ref()
        .map(|lease| session::effective(workspace, state, lease.clone()));
    match (&lease, &effective) {
        (None, _) => coverage.push(row(
            1,
            "Session administration",
            if enabled { "missing" } else { "off" },
            if enabled {
                "no protected session in this worktree".into()
            } else {
                "session protection is not enabled in this repository".into()
            },
            if enabled {
                "crane session start --agent claude --task TASK --ttl 2h"
            } else {
                "an owner runs 'crane session policy init', then approves it"
            },
        )),
        (Some(lease), Some(Ok(effective))) => coverage.push(row(
            1,
            "Session administration",
            "active",
            format!(
                "{} · {} · {} · {} left · generation {}{}",
                lease.mode.name(),
                lease.agent,
                lease.task,
                words(lease.expires_at.saturating_sub(crate::platform::now_unix())),
                lease.generation,
                effective
                    .notes
                    .first()
                    .map(|note| format!(" · {note}"))
                    .unwrap_or_default()
            ),
            "",
        )),
        (Some(lease), Some(Err(error))) => coverage.push(row(
            1,
            "Session administration",
            "blocked",
            error.clone(),
            match lease.state {
                LeaseState::Paused => "crane session resume ID --reason TEXT",
                _ => "crane session start --agent AGENT --task TASK --ttl 2h",
            },
        )),
        (Some(_), None) => {}
    }
    // 2. Pre-tool evaluation
    let agent = lease
        .as_ref()
        .map(|lease| lease.agent.clone())
        .unwrap_or_else(|| "claude".into());
    let hooks = crate::hooks::adapter::AgentKind::parse(&agent)
        .ok()
        .and_then(|kind| crate::hooks::install::validate(kind).ok());
    let registered = hooks.as_ref().is_some_and(|report| report["valid"] == true);
    let capability = super::capability::table()
        .into_iter()
        .find(|capability| capability.agent == agent);
    coverage.push(match (registered, lease.as_ref().map(|lease| lease.mode)) {
        (false, _) => row(2, "Pre-tool evaluation", "missing", format!("{agent} hooks are not registered, so its tool calls are not decided"), &format!("crane agent install --profile {agent}")),
        (true, Some(Mode::Observe)) => row(2, "Pre-tool evaluation", "observing", "observe mode: denials are recorded as would-deny; existing mandatory restrictions still apply".into(), "start the session with --mode enforce"),
        (true, _) => row(2, "Pre-tool evaluation", "active", capability.map(|capability| format!("{}: {}", agent, capability.pre_blocking)).unwrap_or_default(), ""),
    });
    // 3. Sandboxed execution
    coverage.push(match lease.as_ref().map(|lease| lease.mode) {
        Some(Mode::Isolated) if health.healthy => row(
            3,
            "Sandboxed execution",
            "active",
            format!("{} {}: {}", health.backend, health.version, health.reason),
            "",
        ),
        Some(Mode::Isolated) => row(
            3,
            "Sandboxed execution",
            "unavailable",
            health.reason.clone(),
            &health.remediation,
        ),
        _ if health.healthy => row(
            3,
            "Sandboxed execution",
            "off",
            "the agent works in the trusted checkout (enforce mode); isolation is available here"
                .into(),
            "start the session with --mode isolated",
        ),
        _ => row(
            3,
            "Sandboxed execution",
            "off",
            format!("not used; {}", health.reason),
            &health.remediation,
        ),
    });
    // 4. Post-execution verification
    let records = lease
        .as_ref()
        .map(|lease| ops(&dir, &lease.id))
        .unwrap_or_default();
    let missing = records
        .values()
        .filter(|record| {
            record.decision == Decision::Allow
                && record.execution.is_none()
                && record.effect != "read"
        })
        .count();
    let reconcile = lease.as_ref().map_or(0, |lease| lease.reconcile.len());
    coverage.push(match &lease {
        None => row(
            4,
            "Post-execution verification",
            "off",
            "no session to verify".into(),
            "",
        ),
        Some(lease) if missing + reconcile > 0 => row(
            4,
            "Post-execution verification",
            "degraded",
            format!("{missing} allowed operation(s) never reported back; {reconcile} uncertain"),
            &format!("crane session reconcile {}", lease.id),
        ),
        Some(lease) if !lease.coverage_lost.is_empty() => row(
            4,
            "Post-execution verification",
            "degraded",
            lease.coverage_lost.join("; "),
            &format!("crane session close {} --reason TEXT", lease.id),
        ),
        Some(lease) => row(
            4,
            "Post-execution verification",
            "active",
            lease
                .assessment
                .clone()
                .map(|assessment| format!("closed: {assessment}"))
                .unwrap_or_else(|| {
                    format!(
                        "{} operation(s) observed; checked again at close",
                        records.len()
                    )
                }),
            "",
        ),
    });
    // 5. Independent CI verification
    let last = std::fs::read_to_string(dir.join("verdicts").join("last.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let head = crate::platform::git::head(&workspace.root).unwrap_or_default();
    coverage.push(match &last {
        Some(verdict) if verdict["subject"]["head"] == json!(head) => row(
            5,
            "Independent CI verification",
            if verdict["assessment"] == "COMPLIANT" {
                "active"
            } else {
                "degraded"
            },
            format!(
                "{} for HEAD {}",
                verdict["assessment"].as_str().unwrap_or(""),
                &head[..7.min(head.len())]
            ),
            if verdict["assessment"] == "COMPLIANT" {
                ""
            } else {
                "crane verify --base main --head HEAD"
            },
        ),
        Some(verdict) => row(
            5,
            "Independent CI verification",
            "not_run",
            format!(
                "the last verdict ({}) is for another commit",
                verdict["assessment"].as_str().unwrap_or("")
            ),
            "crane verify --base main --head HEAD",
        ),
        None => row(
            5,
            "Independent CI verification",
            "not_run",
            "no verdict on this machine; CI runs it on every pull request".into(),
            "crane verify --base main --head HEAD",
        ),
    });
    // 6. Evidence
    coverage.push(if verification.ok {
        row(
            6,
            "Evidence",
            "active",
            format!(
                "{} entries, chain and checkpoint verify (anchored locally)",
                verification.entries
            ),
            "",
        )
    } else {
        row(
            6,
            "Evidence",
            "degraded",
            verification
                .findings
                .iter()
                .map(|item| item["code"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
                .join(", "),
            "crane evidence verify",
        )
    });
    // Blocked actions, grouped by rule and tool; every event stays countable
    let mut groups: BTreeMap<(String, String), Value> = BTreeMap::new();
    let mut prevented = 0;
    let mut observed = 0;
    if let Some(lease) = &lease {
        for entry in recorder.session(&lease.id).unwrap_or_default() {
            if entry.action == "operation.observed" || entry.action == "worker.ended" {
                observed += 1;
            }
            if entry.action != "operation.decided" {
                continue;
            }
            let authorization = entry.detail["authorization"]
                .as_str()
                .unwrap_or("ALLOW")
                .to_string();
            let would = entry.detail["would"]["rule"].as_str().map(str::to_string);
            let rule = entry.detail["rule"]
                .as_str()
                .map(str::to_string)
                .or(would.clone());
            let Some(rule) = rule else { continue };
            if authorization != "ALLOW" {
                prevented += 1;
            }
            let tool = entry.detail["tool"].as_str().unwrap_or("").to_string();
            let group = groups.entry((rule.clone(), tool.clone())).or_insert_with(|| json!({"rule": rule, "tool": tool, "count": 0, "first_seq": entry.seq,
                "authorization": if would.is_some() && authorization == "ALLOW" { "WOULD_DENY".to_string() } else { authorization.clone() }, "ops": [], "resources": []}));
            group["count"] = json!(group["count"].as_u64().unwrap_or(0) + 1);
            group["last_seq"] = json!(entry.seq);
            if let Some(next) = entry.detail["next"].as_str() {
                group["recorded_next"] = json!(next);
            }
            if let Some(ops) = group["ops"].as_array_mut() {
                if ops.len() < 5 {
                    ops.push(entry.detail["op"].clone());
                }
            }
            if let Some(resources) = group["resources"].as_array_mut() {
                for resource in entry.detail["resources"].as_array().into_iter().flatten() {
                    if resources.len() < 5 && !resources.contains(&resource["path"]) {
                        resources.push(resource["path"].clone());
                    }
                }
            }
        }
    }
    let notices = groups
        .into_values()
        .map(|mut group| {
            let (what, next) = explain(group["rule"].as_str().unwrap_or(""));
            group["which_rule"] = json!(what);
            // The step the decision itself named (latest of the group), else the rule's general one
            let general = next
                .replace("OP", group["ops"][0].as_str().unwrap_or("OP"))
                .replace("ID", lease.as_ref().map_or("ID", |lease| lease.id.as_str()));
            group["next"] = group
                .get("recorded_next")
                .cloned()
                .unwrap_or_else(|| json!(general));
            if let Some(map) = group.as_object_mut() {
                map.remove("recorded_next");
            }
            group
        })
        .collect::<Vec<_>>();
    let pending = pending_list(workspace)
        .into_iter()
        .filter(|item| {
            lease
                .as_ref()
                .is_none_or(|lease| item["session"] == json!(lease.id))
        })
        .collect::<Vec<_>>();
    let quarantine = super::worker::quarantined(&dir)
        .into_iter()
        .filter(|item| lease.as_ref().is_none_or(|lease| item["session"] == json!(lease.id)))
        .map(|item| json!({"id": item["id"], "session": item["session"], "state": item["state"], "stage": item["stage"], "patch": item["patch"],
            "files": item["files"].as_array().map(|files| files.iter().map(|file| file["path"].clone()).collect::<Vec<_>>()),
            "rules": item["findings"].as_array().map(|findings| findings.iter().map(|finding| finding["rule"].clone()).collect::<Vec<_>>()),
            "releasable": item["releasable"], "created_at": item["created_at"]}))
        .collect::<Vec<_>>();
    json!({
        "schema": SCHEMA,
        "enabled": enabled,
        "repository_id": workspace.repository_id,
        "policy": policy_view,
        "session": lease.as_ref().map(session::view),
        "sessions": all.iter().filter(|lease| lease.worktree == here).take(20).map(session::view).collect::<Vec<_>>(),
        "coverage": coverage,
        "counts": {"operations": records.len(), "prevented": prevented, "observed": observed, "pending_approvals": pending.len(), "quarantined": quarantine.len()},
        "notices": notices,
        "pending_approvals": pending,
        "quarantine": quarantine,
        "isolation": health,
        "evidence": {"ok": verification.ok, "entries": verification.entries, "findings": verification.findings,
            "checkpoint": verification.checkpoint.as_ref().map(|checkpoint| json!({"seq": checkpoint.seq, "head": &checkpoint.head[..16.min(checkpoint.head.len())]})), "anchored": verification.anchored},
        "last_verdict": last.map(|verdict| json!({"assessment": verdict["assessment"], "head": verdict["subject"]["head"], "base": verdict["subject"]["base"], "policy_digest": verdict["subject"]["policy_digest"],
            "sessions": verdict["evidence"].as_array().map(|items| items.iter().map(|item| item["session"].clone()).collect::<Vec<_>>())})),
    })
}

/** The class a recorded event puts an operation in, as every surface names it: prevented,
 * observed (would have been prevented; observe mode), quarantined, applied, failed, or unverified
 * Input
    - action: &str - evidence action
    - detail: &Value - its detail
 * Output
    - Option<&'static str> - None for events that are not an operation outcome
*/
pub(crate) fn outcome(action: &str, detail: &Value) -> Option<&'static str> {
    match action {
        "operation.decided" => match detail["authorization"].as_str().unwrap_or("ALLOW") {
            "ALLOW" if detail["would"].is_object() => Some("observed"),
            "ALLOW" => None,
            _ => Some("prevented"),
        },
        "operation.observed" | "operation.reconciled" => {
            match detail["execution"].as_str().unwrap_or("UNKNOWN") {
                "SUCCESS" => Some("applied"),
                "FAILURE" => Some("failed"),
                _ => Some("unverified"),
            }
        }
        // A worker's run is not the change: its promotion decides; only a failed run counts
        "worker.ended" => (detail["execution"] == "FAILURE").then_some("failed"),
        "promotion.applied" => Some("applied"),
        "promotion.quarantined" => Some("quarantined"),
        "promotion.failed" => Some("failed"),
        _ => None,
    }
}

/** What a machine uploads about session protection (structure and state only; no file contents,
 * prompts, command text, or approval reasons): the policy, the newest sessions of this repository
 * with their counts by outcome and a correlated timeline (policy, intended change, actual delta,
 * evidence, CI result), the evidence check, and the last independent verdict
 * Input
    - workspace: &Workspace - repository
 * Output
    - Value - {enabled: false} when the repository has not enabled it
*/
pub(crate) fn collect(workspace: &Workspace) -> Value {
    let Ok(state) = State::load(workspace) else {
        return json!({"error": "the governance state could not be read"});
    };
    if state.protection.is_none() {
        return json!({"schema": SCHEMA, "enabled": false});
    }
    let full = status(workspace, &state, None);
    let Ok(dir) = session::dir(workspace) else {
        return json!({"error": "the trust directory is unavailable"});
    };
    let entries = Recorder::open(&dir).entries().unwrap_or_default();
    let verdict = &full["last_verdict"];
    let verdict_sessions = verdict["sessions"].as_array().cloned().unwrap_or_default();
    let leases = Leases::open(workspace)
        .map(|leases| leases.list())
        .unwrap_or_default();
    let sessions = leases
        .iter()
        .take(50)
        .map(|lease| {
            let mut counts: BTreeMap<&str, u64> = ["prevented", "observed", "quarantined", "applied", "failed", "unverified"].into_iter().map(|key| (key, 0)).collect();
            let mut timeline = Vec::new();
            for entry in entries.iter().filter(|entry| entry.detail["session"] == json!(lease.id)) {
                let class = outcome(&entry.action, &entry.detail);
                if let Some(class) = class {
                    *counts.entry(class).or_default() += 1;
                }
                let stage = match entry.action.as_str() {
                    "session.admitted" | "session.replaced" => "policy",
                    "operation.decided" | "operation.approval_requested" | "operation.approved" | "operation.denied" | "operation.approval_used" | "operation.dispatched" => "intended",
                    "operation.observed" | "operation.reconciled" | "worker.ended" | "promotion.applied" | "promotion.quarantined" | "promotion.failed" | "promotion.empty" | "session.assessed" | "session.contained" => "actual",
                    _ => "session",
                };
                if timeline.len() < 200 {
                    timeline.push(json!({
                        "seq": entry.seq, "at": entry.at, "stage": stage, "event": entry.action, "outcome": class,
                        "op": entry.detail["op"], "tool": entry.detail["tool"], "rule": entry.detail["rule"].as_str().or(entry.detail["would"]["rule"].as_str()),
                        "authorization": entry.detail["authorization"], "execution": entry.detail["execution"],
                        "assessment": entry.detail["assessment"], "policy_version": entry.detail["policy_version"],
                        "files": entry.detail["changed"].as_array().map(|items| items.iter().map(|item| json!({"path": item["path"], "status": item["status"], "attribution": item["attribution"]})).collect::<Vec<_>>()),
                    }));
                }
            }
            let ci = verdict_sessions.contains(&json!(lease.id)).then(|| json!({"assessment": verdict["assessment"], "head": verdict["head"], "base": verdict["base"]}));
            let mut view = session::view(lease);
            view["counts"] = json!(counts);
            view["timeline"] = json!(timeline);
            view["ci"] = ci.unwrap_or(Value::Null);
            if let Some(map) = view.as_object_mut() {
                // Where the person's worktree is and who they are stay on the machine
                map.remove("baseline");
                map.remove("approvals");
                // A person's free-text reasons stay on the machine too (only the state travels)
                map.remove("state_reason");
            }
            view
        })
        .collect::<Vec<_>>();
    // Coverage reasons that quote a person's words keep only their code
    let coverage = full["coverage"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    let mut row = row.clone();
                    let reason = row["reason"].as_str().unwrap_or("").to_string();
                    if let Some((code, _)) = reason
                        .split_once(": ")
                        .filter(|(code, _)| code.starts_with("SESSION_"))
                    {
                        row["reason"] = json!(format!("{code} (the reason stays on the machine)"));
                    }
                    row
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({
        "schema": SCHEMA, "enabled": true, "policy": full["policy"], "sessions": sessions, "coverage": coverage,
        "evidence": {"ok": full["evidence"]["ok"], "entries": full["evidence"]["entries"], "anchored": full["evidence"]["anchored"],
            "findings": full["evidence"]["findings"].as_array().map(|items| items.iter().map(|item| item["code"].clone()).collect::<Vec<_>>())},
        "isolation": {"healthy": full["isolation"]["healthy"], "backend": full["isolation"]["backend"], "platform": full["isolation"]["platform"]},
        "last_verdict": verdict,
    })
}

/** What a rule means and what can be done next
 * Input
    - rule: &str - reason code
 * Output
    - (&'static str, &'static str) - the rule in words and the next step (OP and ID are filled in)
*/
pub(crate) fn explain(rule: &str) -> (&'static str, &'static str) {
    match rule {
        "SESSION_REQUIRED" => (
            "changes need a protected session",
            "a person starts one: crane session start --agent AGENT --task TASK --ttl 2h",
        ),
        "SESSION_PAUSED" => (
            "the session is paused",
            "a person resumes it: crane session resume ID --reason TEXT",
        ),
        "SESSION_REVOKED" => ("the session was revoked", "a person starts a new session"),
        "SESSION_EXPIRED" => (
            "the session's time ran out",
            "a person renews it or starts a new one",
        ),
        "ISOLATION_REQUIRED" => (
            "this session's changes happen only in its isolated worker",
            "crane session run ID -- COMMAND",
        ),
        "OUT_OF_TASK_SCOPE" => (
            "the file is outside the task's write scope",
            "stay in the task's files, or start a session with a wider scope",
        ),
        "OPAQUE_COMMAND" => (
            "a compound or opaque command cannot be soundly evaluated",
            "split it into simple commands, or use an isolated session",
        ),
        "EXECUTE_APPROVAL" | "OWNER_APPROVAL" => (
            "an owner approves this exact operation first",
            "crane session approve OP --reason TEXT",
        ),
        "UNKNOWN_TOOL" => (
            "the tool has no known effect, so the policy decides it",
            "use a known tool, or an owner changes the policy",
        ),
        "APPROVAL_ARGUMENTS_CHANGED" | "APPROVAL_MISMATCH" => (
            "the approval was for different arguments or state",
            "ask again: crane session approve OP --reason TEXT",
        ),
        "APPROVAL_USED" => (
            "approvals are single-use",
            "ask again: crane session approve OP --reason TEXT",
        ),
        "BUDGET_EXHAUSTED" => (
            "the session used its operation budget",
            "a person starts a new session",
        ),
        "NETWORK_NOT_ALLOWED" => (
            "the destination is not allowed for this session",
            "start a session that lists it, within the policy",
        ),
        "EVIDENCE_UNAVAILABLE" => (
            "evidence is mandatory and could not be recorded",
            "crane evidence verify, then fix the trust directory",
        ),
        "POLICY_RETIRED" | "POLICY_UNVERIFIED" => (
            "the signed policy does not apply",
            "an owner restores or approves the policy",
        ),
        "PRESERVED_SELECTION" => (
            "protected code cannot be edited",
            "change only the target code; ask the owner if the protected method must change",
        ),
        _ => ("a Crane rule", "crane session status"),
    }
}
