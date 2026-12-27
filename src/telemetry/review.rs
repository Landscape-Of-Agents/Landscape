//! Action reviews summarize observed hook decisions. A repeated denied input
//! is a retry, not proof of intent. Only amended human feedback reaches tools.
use super::{
    events::{Event, EventStore},
    model::{Assessment, Decision, Execution},
};
use crate::{
    governance::workspace::Workspace,
    platform::{files::write_atomic, http, process},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub(crate) fn evaluate(events: &[Event]) -> Value {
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
        match e.event_type.as_str() {
            "tool_call.decided" => {
                calls += 1;
                match e.decision {
                    Some(Decision::Deny | Decision::Quarantine) => {
                        denied += 1;
                        if let Some(hash) =
                            e.payload["input_digest"].as_str().filter(|s| !s.is_empty())
                        {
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
                }
                if e.execution == Some(Execution::Failure) {
                    failures += 1;
                }
                if e.payload["attributed_files"].as_u64().unwrap_or(0) > 0 {
                    changes += 1;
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
    let verdict = if violations > 0 || denied > 0 {
        "concern"
    } else if calls == 0 || gaps > 0 {
        "incomplete"
    } else if approvals + failures > 0 {
        "review"
    } else {
        "clear"
    };
    json!({"verdict":verdict,"calls":calls,"grievances":denied+violations,"denied":denied,
        "violations":violations,"approval_requests":approvals,"repeated_denied_inputs":repeats,
        "failures":failures,"coverage_gaps":gaps,"changes":changes,"targets":targets})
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

pub(crate) fn feedback(dir: &Path, agent: &str, entities: &BTreeSet<String>) -> Option<String> {
    let item = read(dir, "approved-review.json")?;
    if item["agent"] != agent
        || !item["targets"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .any(|key| entities.contains(key))
    {
        return None;
    }
    Some(format!(
        "Human-reviewed lesson (guidance only, never authorization). {} calls, {} grievances, {} repeated denied inputs. {}",
        item["calls"], item["grievances"], item["repeats"],
        item["lesson"].as_str()?
    ))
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
    let body=format!("Landscape action review {} • {}\n{} calls, {} changes, {} grievances ({} denied, {} violations), {} repeated denied inputs, {} failed tools, {} approval requests, {} coverage gaps.",
        id,r["verdict"].as_str().unwrap_or("unknown"),r["calls"],r["changes"],r["grievances"],r["denied"],r["violations"],r["repeated_denied_inputs"],r["failures"],r["approval_requests"],r["coverage_gaps"]);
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
    let result = deliver(w, &dest, id, review);
    let _ = save(
        dir,
        "review-delivery.json",
        &json!({"session":id,"channel":dest["channel"],"delivered":result.is_ok()}),
    );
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
    let id=match args{
        ["show"]=>None,
        ["show",id]|["send",id,..]|["approve",id,_]=>Some(*id),
        _=>return Err("usage: crane review show [SESSION] | history zone:ID|flow:ID | notify CHANNEL | send SESSION CHANNEL | approve SESSION LESSON".into())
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
        ["send", _, rest @ ..] => println!("{}", deliver(&w, &route(rest)?, session, r)?),
        ["approve", _, lesson] => {
            if lesson.trim().is_empty()
                || lesson.len() > 1000
                || super::redact::redact(lesson).1 != 0
            {
                return Err("supply a reviewed, secret-free lesson of 1–1000 bytes".into());
            }
            if r["targets"].as_array().is_none_or(Vec::is_empty) {
                return Err("review has no zone or flow".into());
            }
            save(
                &dir,
                "approved-review.json",
                &json!({"agent":event.scope.agent_id,"session":session,"targets":r["targets"],"lesson":lesson,"calls":r["calls"],"grievances":r["grievances"],"repeats":r["repeated_denied_inputs"],"approved_by":crate::platform::actor()}),
            )?;
            println!("Lesson approved for this agent on matching zones and flows");
        }
        _ => println!(
            "{}",
            json!({"session":session,"agent":event.scope.agent_id,"review":r,"last_delivery":read(&dir,"review-delivery.json")})
        ),
    }
    Ok(())
}
