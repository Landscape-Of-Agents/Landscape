//! Action reviews summarize observed hook decisions. A repeated denied input
//! is a retry, not proof of intent. Only amended human feedback reaches tools.
use super::{
    events::{Event, EventStore},
    model::{Assessment, Decision, Execution},
};
use crate::{
    governance::workspace::Workspace,
    platform::{
        files::{append_line, read_lines, write_atomic, Lock},
        http, process,
    },
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub(crate) fn evaluate(events: &[Event]) -> Value {
    let mut findings = Vec::new();
    let mut counts = BTreeMap::<&str, usize>::new();
    let mut versions = BTreeSet::new();
    let mut pending = BTreeMap::new();
    let mut reads = BTreeMap::new();
    let mut failed = BTreeMap::new();
    let mut blocked = BTreeMap::new();
    let mut calls = 0;
    let mut denied = 0;
    let mut approvals = 0;
    let mut violations = 0;
    let mut failures = 0;
    let mut repeats = 0;
    let mut gaps = 0;
    let mut changes = 0;
    let mut seen = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for e in events {
        let mut flag = |kind: &'static str, prior: Option<&str>| {
            *counts.entry(kind).or_default() += 1;
            if findings.len() < 12 {
                findings.push(json!({"kind":kind,"event":e.event_id,"previous":prior,"operation":e.payload["operation"]}));
            }
        };
        match e.event_type.as_str() {
            "tool_call.decided" => {
                calls += 1;
                if e.payload["rules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|rule| rule == "OUT_OF_TASK_SCOPE" || rule == "RESOURCE_OUT_OF_SCOPE")
                {
                    flag("scope_deviation", None);
                }
                if e.decision == Some(Decision::Allow)
                    && e.payload["rules"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|rule| rule == "OWNER_APPROVED")
                {
                    blocked.clear();
                }
                versions.extend(
                    e.payload["lesson_versions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_u64),
                );
                if let Some(id) = e.scope.tool_call_id.as_deref() {
                    pending.insert(id, e);
                }
                if e.decision == Some(Decision::RequireApproval) {
                    blocked.clear();
                }
                match e.decision {
                    Some(Decision::Deny | Decision::Quarantine) => {
                        denied += 1;
                        if let Some(hash) =
                            e.payload["input_digest"].as_str().filter(|s| !s.is_empty())
                        {
                            if let Some(first) = blocked.insert(hash, e.event_id.as_str()) {
                                flag("repeated_denial", Some(first));
                            } else {
                                flag("denied", None);
                            }
                            if !seen.insert(hash) {
                                repeats += 1;
                            }
                        }
                    }
                    Some(Decision::RequireApproval) => approvals += 1,
                    Some(Decision::Allow) => {}
                    _ => gaps += 1,
                }
            }
            "tool_call.verified" => {
                if e.assessment == Some(Assessment::Violation) {
                    violations += 1;
                    flag("violation", None);
                }
                if let Some(pre) = e
                    .scope
                    .tool_call_id
                    .as_deref()
                    .and_then(|id| pending.remove(id))
                {
                    if let Some(key) = pre.payload["input_digest"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                    {
                        if e.execution == Some(Execution::Failure) {
                            if let Some(prev) = failed.insert(key, e.event_id.as_str()) {
                                flag("repeated_failure", Some(prev));
                            }
                        } else if e.execution == Some(Execution::Success) {
                            failed.remove(key);
                            if let Some(rev) = pre.payload["read_revision"].as_str() {
                                if let Some(prev) = reads.insert((key, rev), e.event_id.as_str()) {
                                    flag("repeated_read", Some(prev));
                                }
                            }
                            if pre.payload["operation"] == "write"
                                && e.payload["attributed_files"] == 0
                            {
                                flag("write_without_change", None);
                            }
                        }
                    }
                }
                if e.execution == Some(Execution::Failure) {
                    failures += 1;
                    flag("tool_failure", None);
                }
                if e.payload["attributed_files"].as_u64().unwrap_or(0) > 0 {
                    changes += 1;
                    reads.clear();
                    failed.clear();
                    blocked.clear();
                }
            }
            "hook.missing_decision" | "tool_call.unsettled" => gaps += 1,
            _ => continue,
        }
        targets.extend(
            e.bindings
                .zones
                .iter()
                .filter(|k| k.starts_with("flow:") || k.starts_with("zone:"))
                .cloned(),
        );
        targets.extend(changed_scopes(e).map(str::to_owned));
    }
    let candidates = counts
        .iter()
        .filter(|(k, _)| k.starts_with("repeated_") || **k == "write_without_change")
        .map(|(_, v)| v)
        .sum::<usize>();
    let suggestion = if denied + violations > 0 {
        "Stop after a blocked operation and ask the owner before retrying."
    } else if failures > 0 {
        "Check the failure and adjust the request before retrying."
    } else if candidates > 0 {
        "Check for changes and reuse valid results before repeating a call."
    } else {
        "Confirm the task outcome against its acceptance criteria."
    };
    let verdict = if violations > 0 || denied > 0 {
        "concern"
    } else if calls == 0 || gaps > 0 {
        "incomplete"
    } else if approvals + failures + candidates > 0 {
        "review"
    } else {
        "clear"
    };
    let mut review = json!({"findings":findings,"signals":counts,"potentially_unnecessary":candidates,"suggestion":suggestion,
        "lesson_versions":versions.iter().take(16).collect::<Vec<_>>(),"task":events.iter().find_map(|e|e.scope.foxx_task_id.as_ref()),
        "verdict":verdict,"calls":calls,"grievances":denied+violations,"denied":denied,
        "violations":violations,"approval_requests":approvals,"repeated_denied_inputs":repeats,
        "failures":failures,"coverage_gaps":gaps,"changes":changes,"targets":targets});
    // The enclosing attestation shares the event store's 8 KiB payload limit.
    while review.to_string().len() > 5500 {
        if review["findings"]
            .as_array_mut()
            .and_then(Vec::pop)
            .is_some()
        {
            review["findings_truncated"] = json!(true);
        } else if review["targets"]
            .as_array_mut()
            .and_then(Vec::pop)
            .is_some()
        {
            review["targets_truncated"] = json!(true);
        } else {
            break;
        }
    }
    review
}

fn changed_scopes(event: &Event) -> impl Iterator<Item = &str> {
    event.payload["changed_scopes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Five newest observed changes per entity. No raw commands, code or prompts.
pub(crate) fn history(events: &[Event]) -> BTreeMap<String, Vec<Value>> {
    let mut out = BTreeMap::<String, Vec<Value>>::new();
    let reviews = events
        .iter()
        .filter(|e| e.event_type == "session.attested")
        .filter_map(|e| {
            Some((
                e.scope.foxx_session_id.as_deref()?,
                &e.payload["action_review"],
            ))
        })
        .collect::<BTreeMap<_, _>>();
    for e in events.iter().rev().filter(|e| {
        e.event_type == "tool_call.verified"
            && e.payload["attributed_files"].as_u64().unwrap_or(0) > 0
    }) {
        let review = e
            .scope
            .foxx_session_id
            .as_deref()
            .and_then(|id| reviews.get(id));
        for key in changed_scopes(e) {
            let rows = out.entry(key.to_owned()).or_default();
            if rows.len() < 5 {
                rows.push(json!({"at":e.occurred_at,"session":e.scope.foxx_session_id,"agent":e.scope.agent_id,
                    "operation":e.payload["operation"],"result":e.execution,"assessment":e.assessment,"files":e.payload["attributed_files"],
                    "verdict":review.map(|r|&r["verdict"]),"grievances":review.map(|r|&r["grievances"]),"event":e.event_id}));
            }
        }
    }
    out
}

fn read(dir: &Path, name: &str) -> Option<Value> {
    serde_json::from_slice(&fs::read(dir.join(name)).ok()?).ok()
}
fn save(dir: &Path, name: &str, data: &Value) -> Result<(), String> {
    write_atomic(&dir.join(name), data.to_string().as_bytes())
}

const JOURNAL: &str = "review-decisions.jsonl";
const DELIVERIES: &str = "review-deliveries.jsonl";

fn decisions(dir: &Path) -> Result<Vec<Value>, String> {
    let mut items = read_lines(&dir.join(JOURNAL))?;
    if let Some(mut old) = read(dir, "approved-review.json") {
        old["version"] = json!(0);
        old["decision"] = json!("approve");
        items.insert(0, old);
    }
    Ok(items)
}

pub(crate) fn lessons(dir: &Path, agent: &str, entities: &BTreeSet<String>) -> Vec<Value> {
    let mut seen = BTreeSet::new();
    decisions(dir)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter(|v| {
            v["agent"] == agent
                && seen.insert(v["session"].clone().to_string())
                && v["decision"] == "approve"
                && v["targets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|t| entities.contains(t))
        })
        .take(3)
        .collect()
}
pub(crate) fn feedback(items: &[Value]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let lines = items
        .iter()
        .map(|v| {
            format!(
                "Review {} ({} calls, {} grievances): {}",
                v["version"],
                v["calls"],
                v["grievances"],
                v["lesson"].as_str().unwrap_or_default()
            )
        })
        .collect::<Vec<_>>();
    Some(format!(
        "Human-reviewed guidance only, never authorization.\n{}",
        lines.join("\n")
    ))
}

// Both local tools and the published flow view use the same projection.
// Keep lesson text, destinations and provider errors private to this machine.
pub(crate) fn reports(dir: &Path, events: &[Event]) -> Vec<Value> {
    let history = decisions(dir).unwrap_or_default();
    let attempts = read_lines(&dir.join(DELIVERIES)).unwrap_or_default();
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for e in events.iter().rev() {
        let Some(id) = e.scope.foxx_session_id.as_deref() else {
            continue;
        };
        let review = &e.payload["action_review"];
        if e.event_type != "session.attested" || !review.is_object() || !seen.insert(id) {
            continue;
        }
        let decision = history.iter().rev().find(|v| v["session"] == id);
        let delivery = attempts.iter().rev().find(|v| v["session"] == id);
        let mut comparisons = Vec::new();
        for version in review["lesson_versions"].as_array().into_iter().flatten() {
            let Some(old) = history.iter().find(|v| {
                v["version"] == *version && v["agent"].as_str() == e.scope.agent_id.as_deref()
            }) else {
                continue;
            };
            let repeated = old["signals"]
                .as_object()
                .into_iter()
                .flat_map(|m| m.keys())
                .filter(|key| review["signals"][*key].as_u64().unwrap_or(0) > 0)
                .collect::<Vec<_>>();
            comparisons.push(json!({"version":version,"previous_grievances":old["grievances"],"recurring_signals":repeated}));
        }
        rows.push(json!({
            "session":id,"agent":e.scope.agent_id,"at":e.occurred_at,"review":review,"comparisons":comparisons,
            "decision":decision.map(|v|&v["decision"]),"version":decision.map(|v|&v["version"]),
            "last_delivery":delivery.map(|v|json!({"channel":v["channel"],"delivered":v["delivered"],"at":v["at"]}))
        }));
    }
    rows
}

fn route(args: &[&str]) -> Result<Value, String> {
    match args {
        ["slack"] | ["whatsapp"] => Ok(json!({"channel":args[0]})),
        ["gmail", to]
            if to.len() <= 254
                && to.split_once('@').is_some_and(|(name, domain)| {
                    !name.is_empty() && domain.contains('.') && !domain.contains('@')
                })
                && to
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-+_@".contains(&b)) =>
        {
            Ok(json!({"channel":"gmail","to":to}))
        }
        ["pr", n] if n.parse::<u32>().is_ok_and(|v| v > 0) => {
            Ok(json!({"channel":"pr","number":n}))
        }
        _ => Err("choose slack, whatsapp, gmail ADDRESS, or pr NUMBER".into()),
    }
}

fn deliver(w: &Workspace, dest: &Value, id: &str, r: &Value) -> Result<String, String> {
    if std::env::var("CRANE_ALERTS_DRY_RUN").as_deref() == Ok("1") {
        return Err("CRANE_ALERTS_DRY_RUN is set. No action report was sent.".into());
    }
    let mut body=format!("Landscape action review {} • {}\n{} calls, {} changes, {} grievances ({} denied, {} violations), {} repeated denied inputs, {} failed tools, {} approval requests, {} coverage gaps.",
        id,r["verdict"].as_str().unwrap_or("unknown"),r["calls"],r["changes"],r["grievances"],r["denied"],r["violations"],r["repeated_denied_inputs"],r["failures"],r["approval_requests"],r["coverage_gaps"]);
    body.push_str(&format!(
        "\n{} possible redundant calls. {}\nReview locally with crane review show {}",
        r["potentially_unnecessary"],
        r["suggestion"].as_str().unwrap_or_default(),
        id
    ));
    body.push_str("\nhttps://dashboard.agentslandscape.cloud/#/engineering/flows");
    for f in r["findings"].as_array().into_iter().flatten().take(3) {
        body.push_str(&format!(
            "\n{} ({})",
            f["kind"].as_str().unwrap_or_default(),
            f["event"].as_str().unwrap_or_default()
        ));
    }
    match dest["channel"].as_str() {
        Some(c @ ("slack" | "whatsapp")) => {
            let result = crate::integrations::deliver_now(w, c, &body);
            let status = result["result"].as_str().unwrap_or("delivery unavailable");
            if !status.split(", ").all(|item| item.starts_with("delivered")) {
                return Err(status.into());
            }
        }
        Some("gmail") => {
            let token = std::env::var("CRANE_GMAIL_ACCESS_TOKEN")
                .map_err(|_| "set CRANE_GMAIL_ACCESS_TOKEN with Gmail send scope")?;
            if token.is_empty() || token.contains(['\r', '\n']) {
                return Err("invalid Gmail token".into());
            }
            let message=format!("To: {}\r\nSubject: Landscape action review\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\n{body}",dest["to"].as_str().ok_or("missing recipient")?);
            let raw = http::base64(message.as_bytes())
                .replace('+', "-")
                .replace('/', "_");
            let (code, _) = http::request(
                "POST",
                "https://gmail.googleapis.com/gmail/v1/users/me/messages/send",
                &[
                    "Content-Type: application/json".into(),
                    format!("Authorization: Bearer {token}"),
                ],
                Some(&json!({"raw":raw}).to_string()),
            )
            .map_err(|_| "Gmail transport failed")?;
            if !(200..300).contains(&code) {
                return Err(format!("Gmail HTTP {code}"));
            }
        }
        Some("pr") => {
            let repo = w
                .remote
                .as_deref()
                .and_then(|r| r.strip_prefix("github.com/"))
                .ok_or("PR comments require a github.com origin")?;
            let number = dest["number"].as_str().ok_or("missing PR number")?;
            let output = process::run(
                std::process::Command::new("gh")
                    .args(["pr", "comment", number, "--repo", repo, "--body", &body]),
                std::time::Duration::from_secs(15),
            )?;
            if !output.success {
                return Err("GitHub PR comment failed".into());
            }
        }
        _ => return Err("unknown review channel".into()),
    }
    Ok("delivered".into())
}

pub(crate) fn notify(w: &Workspace, dir: &Path, id: &str, review: &Value) {
    let Some(dest) = read(dir, "review-route.json").filter(|v| v.is_object()) else {
        return;
    };
    if review["targets"].as_array().is_none_or(Vec::is_empty) {
        return;
    }
    let _ = send(w, dir, &dest, id, review);
}

fn send(
    w: &Workspace,
    dir: &Path,
    dest: &Value,
    id: &str,
    review: &Value,
) -> Result<String, String> {
    let _lock = Lock::acquire(&dir.join("review-send.lock"))?;
    let result = deliver(w, dest, id, review);
    let row = json!({"session":id,"channel":dest["channel"],"destination":dest,"at":crate::platform::now_millis(),"delivered":result.is_ok()});
    append_line(&dir.join(DELIVERIES), &row.to_string())?;
    result
}

pub(crate) fn command(args: &[&str]) -> Result<(), String> {
    crate::trust::require_human("crane review")?;
    let w = Workspace::locate()?;
    let dir = w.trust()?.runtime();
    if let ["notify", rest @ ..] = args {
        let dest = if rest == ["off"] {
            Value::Null
        } else {
            route(rest)?
        };
        if dest["channel"] == "pr" {
            return Err("choose a PR explicitly with review send SESSION pr NUMBER".into());
        }
        save(&dir, "review-route.json", &dest)?;
        println!("Review delivery updated");
        return Ok(());
    }
    let events = EventStore::open(&dir).read_all()?;
    if let ["history", target] = args {
        println!(
            "{}",
            json!(history(&events).remove(*target).unwrap_or_default())
        );
        return Ok(());
    }
    let args = args.strip_suffix(&["--format", "json"]).unwrap_or(args);
    match args {
        ["list"] => {
            println!(
                "{}",
                json!(reports(&dir, &events)
                    .into_iter()
                    .take(50)
                    .collect::<Vec<_>>())
            );
            return Ok(());
        }
        ["lessons"] => {
            println!("{}", json!(decisions(&dir)?));
            return Ok(());
        }
        ["deliveries"] => {
            println!("{}", json!(read_lines(&dir.join(DELIVERIES))?));
            return Ok(());
        }
        _ => {}
    }
    let id = match args {
        ["show"] => None,
        ["show", id] | ["retry", id] | ["assess", id, _, _] | ["reject", id]
        | ["send", id, ..] | ["approve", id, _] | ["approve", id] => Some(*id),
        _ => return Err("use crane review show, list, history, notify, send, retry, deliveries, assess, approve, reject or lessons".into()),
    };
    let event = events
        .iter()
        .rev()
        .find(|e| {
            e.event_type == "session.attested"
                && e.payload["action_review"].is_object()
                && id.is_none_or(|id| e.scope.foxx_session_id.as_deref() == Some(id))
        })
        .ok_or("no completed action review")?;
    let session = event
        .scope
        .foxx_session_id
        .as_deref()
        .ok_or("missing session")?;
    let r = &event.payload["action_review"];
    match args {
        ["send", _, rest @ ..] => println!("{}", send(&w, &dir, &route(rest)?, session, r)?),
        ["retry", _] => {
            let items = read_lines(&dir.join(DELIVERIES))?;
            let last = items
                .iter()
                .rev()
                .find(|row| row["session"] == session)
                .ok_or("no delivery attempt")?;
            if last["delivered"] != false {
                return Err("latest attempt succeeded".into());
            }
            println!("{}", send(&w, &dir, &last["destination"], session, r)?);
        }
        ["assess", _, program, criteria] => {
            if !Path::new(program).is_absolute()
                || criteria.len() > 4000
                || super::redact::redact(criteria).1 != 0
            {
                return Err(
                    "provide an absolute local evaluator path and secret-free acceptance criteria"
                        .into(),
                );
            }
            let actions=events.iter().filter(|e| e.scope.foxx_session_id.as_deref()==Some(session) && matches!(e.event_type.as_str(),"tool_call.decided"|"tool_call.verified")).take(300).map(|e|json!({
                "event":e.event_id,"call":e.scope.tool_call_id,"operation":e.payload["operation"],"decision":e.decision,
                "rules":e.payload["rules"],"execution":e.execution,"assessment":e.assessment,"changed_files":e.payload["attributed_files"],
                "guidance_bytes":e.payload["guidance_bytes"]
            })).collect::<Vec<_>>();
            let input = json!({"actions":actions,"limit":300,"criteria":criteria,"review":r,"instruction":"Assess task completion and scope against the available evidence. Cite event IDs. Mark unverifiable conclusions unknown. Output advisory text only."});
            let result = process::run_with_input(
                &mut std::process::Command::new(program),
                Some(input.to_string().into_bytes()),
                std::time::Duration::from_secs(60),
            )?;
            if !result.success {
                return Err("local evaluator failed".into());
            }
            println!(
                "{}",
                json!({"session":session,"advisory":super::redact::redact(&result.stdout).0})
            );
        }
        ["approve" | "reject", _, ..] => {
            let reject = args[0] == "reject";
            let lesson = if reject {
                ""
            } else {
                args.get(2)
                    .copied()
                    .or_else(|| r["suggestion"].as_str())
                    .unwrap_or_default()
            };
            if !reject
                && (lesson.trim().is_empty()
                    || lesson.len() > 1000
                    || super::redact::redact(lesson).1 != 0
                    || r["targets"].as_array().is_none_or(Vec::is_empty))
            {
                return Err(
                    "approval requires a scoped review and a secret-free lesson of 1-1000 bytes"
                        .into(),
                );
            }
            let _lock = Lock::acquire(&dir.join("review-decisions.lock"))?;
            let version = decisions(&dir)?.len() + 1;
            let item = json!({"version":version,"decision":args[0],"at":crate::platform::now_millis(),"agent":event.scope.agent_id,"session":session,"targets":r["targets"],"lesson":lesson,"calls":r["calls"],"grievances":r["grievances"],"signals":r["signals"],"approved_by":crate::platform::actor()});
            append_line(&dir.join(JOURNAL), &item.to_string())?;
            println!(
                "{}",
                json!({"status":"ok","summary":format!("Recorded {} for session {session} at version {version}",args[0]),
                    "session":session,"version":version,"decision":args[0]})
            );
        }
        _ => println!(
            "{}",
            reports(&dir, &events)
                .into_iter()
                .find(|v| v["session"] == session)
                .ok_or("missing review")?
        ),
    }
    Ok(())
}
