// crane session, crane doctor, crane verify, crane evidence: the command line of session
// protection (src/protection). Every command answers with one Response (text and --format json
// describe the same result) and the CLI's exit conventions: 0 ok, 3 denied or failed, 4 approval
// or review required, 5 unresolved. 'crane session current' and 'crane session .' keep their
// earlier meaning (the observed hook sessions, src/cli/runtime.rs).

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::cli::args::Args;
use crate::cli::protocol::{finish, parse, Response, Status};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::platform::actor;
use crate::protection::evidence::Recorder;
use crate::protection::model::Mode;
use crate::protection::{
    capability, delta, hook, policy, report, sandbox, session, verifier, worker,
};

/** The usage of 'crane session' */
pub(crate) const USAGE: &str = "usage:
  crane session start --agent AGENT --task TASK [--mode observe|enforce|isolated] [--ttl 2h|30m|90s]
        [--operations N] [--effects read,write,execute] [--scope GLOB,GLOB] [--network HOST,HOST]
  crane session status [ID] | list | capabilities
  crane session renew ID --ttl 2h --reason TEXT | pause ID --reason TEXT | resume ID --reason TEXT
  crane session revoke ID --reason TEXT | close ID --reason TEXT | reconcile ID
  crane session approvals | approve OP --reason TEXT | deny OP --reason TEXT
  crane session run ID [--expose DIR,DIR] [--no-promote] -- COMMAND ...   (isolated sessions; Linux)
  crane session promote ID
  crane session quarantine [list] | show QID [--diff] | discard QID --reason TEXT | review QID --reason TEXT
  crane session policy init [--force] | show | diff | approve --confirm POLICY_VERSION --reason TEXT [--reactivate]
  crane session policy retire --reason TEXT | disable --reason TEXT
  crane session bench [--runs N]
  crane session report   (the session part of this machine's upload, as DataSea receives it)
  crane session current [SESSION_ID] | crane session .   (observed hook sessions)";

/** Run 'crane session'
 * Input
    - args: &[String] - arguments after "session"
 * Output
    - Result<(), String>
*/
pub(crate) fn session(args: &[String]) -> Result<(), String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let rest = |count: usize| args.get(count..).unwrap_or_default();
    match words.as_slice() {
        ["current", ..] | ["."] => super::runtime::session(args),
        ["start", ..] => start(rest(1)),
        ["status", ..] => status(rest(1)),
        ["list", ..] => list(rest(1)),
        ["capabilities", ..] => capabilities(rest(1)),
        [verb @ ("renew" | "pause" | "resume" | "revoke"), ..] => control(verb, rest(1)),
        ["close", ..] => close(rest(1)),
        ["reconcile", ..] => reconcile(rest(1)),
        ["approvals", ..] => approvals(rest(1)),
        ["approve", ..] => approve(rest(1), true),
        ["deny", ..] => approve(rest(1), false),
        ["run", ..] => run(rest(1)),
        ["promote", ..] => promote(rest(1)),
        ["quarantine", ..] => quarantine(rest(1)),
        ["policy", ..] => policy_command(rest(1)),
        ["bench", ..] => bench(rest(1)),
        ["report", ..] => report(rest(1)),
        _ => Err(USAGE.into()),
    }
}

/** 'report': the session protection part of this machine's upload, as DataSea receives it
 * (nothing is sent)
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn report(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let workspace = Workspace::locate()?;
    let view = report::collect(&workspace);
    let lines = vec![serde_json::to_string_pretty(&view).map_err(|error| error.to_string())?];
    finish(
        &args,
        Response::new(
            "session.report",
            Status::Ok,
            "the session part of this machine's upload (nothing was sent)",
        )
        .data(view),
        &lines,
    )
}

/** Answer a refusal "CODE: message" with its reason code (exit 3, or 5 for unresolved states)
 * Input
    - args: &Args - options
    - command: &str - command name
    - error: String - the refusal
    - next: &str - what to do next
 * Output
    - Result<(), String>
*/
fn refused(args: &Args, command: &str, error: String, next: &str) -> Result<(), String> {
    let Some((code, message)) = error.split_once(": ").filter(|(code, _)| {
        !code.is_empty() && code.chars().all(|c| c.is_ascii_uppercase() || c == '_')
    }) else {
        return Err(error);
    };
    let status = match code {
        "ISOLATION_UNAVAILABLE" | "EVIDENCE_UNAVAILABLE" | "POLICY_UNVERIFIED" => {
            Status::Unresolved
        }
        _ => Status::Denied,
    };
    let (rule, fallback) = report::explain(code);
    let next = if next.is_empty() { fallback } else { next };
    let response = Response::new(command, status, message.to_string())
        .reasons([code.to_string()])
        .data(json!({"code": code, "message": message, "rule": rule, "next": next}));
    finish(args, response, &[format!("Next: {next}")])
}

/** Parse a duration: 90s, 30m, 2h, or plain minutes
 * Input
    - text: &str - duration
 * Output
    - Result<u64, String> - seconds
*/
fn seconds(text: &str) -> Result<u64, String> {
    let text = text.trim();
    let (number, unit) = text.split_at(
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    let value = number
        .parse::<u64>()
        .map_err(|_| format!("TTL_INVALID: '{text}' is not a duration such as 2h, 30m, or 90s"))?;
    match unit {
        "s" => Ok(value),
        "m" | "" => Ok(value * 60),
        "h" => Ok(value * 3600),
        _ => Err(format!(
            "TTL_INVALID: '{text}' is not a duration such as 2h, 30m, or 90s"
        )),
    }
}

/** A comma-separated list
 * Input
    - value: Option<String> - option value
 * Output
    - Option<Vec<String>>
*/
fn list_of(value: Option<String>) -> Option<Vec<String>> {
    value.map(|text| {
        text.split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect()
    })
}

/** Lines for a lease
 * Input
    - view: &Value - session::view
 * Output
    - Vec<String>
*/
fn lease_lines(view: &Value) -> Vec<String> {
    vec![
        format!(
            "  session    {} (generation {}) {}",
            view["id"].as_str().unwrap_or(""),
            view["generation"],
            view["state"].as_str().unwrap_or("")
        ),
        format!(
            "  agent      {} · task {} · mode {}",
            view["agent"].as_str().unwrap_or(""),
            view["task"].as_str().unwrap_or(""),
            view["mode"].as_str().unwrap_or("")
        ),
        format!(
            "  policy     {} · {} s left · operations {}/{}",
            view["policy_version"].as_str().unwrap_or(""),
            view["remaining_seconds"],
            view["operations"]["used"],
            view["operations"]["max"]
        ),
        format!(
            "  scope      {}",
            view["write_scopes"]
                .as_array()
                .map(|items| items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default()
        ),
    ]
}

/** 'start': admit a session
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn start(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &[
            "agent",
            "task",
            "mode",
            "ttl",
            "operations",
            "effects",
            "scope",
            "network",
        ],
        &[],
    )?;
    let workspace = Workspace::locate()?;
    let ttl = match args.value("ttl").map(|text| seconds(&text)).transpose() {
        Ok(ttl) => ttl.unwrap_or(2 * 3600),
        Err(error) => return refused(&args, "session.start", error, ""),
    };
    let mode = match args
        .value("mode")
        .map(|text| Mode::parse(&text))
        .transpose()
    {
        Ok(mode) => mode,
        Err(error) => return refused(&args, "session.start", error, ""),
    };
    let request = session::Request {
        agent: args.value("agent").unwrap_or_default(),
        task: args.value("task").unwrap_or_default(),
        mode,
        minutes: 0,
        seconds: Some(ttl),
        operations: args.value("operations").and_then(|text| text.parse().ok()),
        effects: list_of(args.value("effects")),
        scopes: list_of(args.value("scope")),
        network: list_of(args.value("network")),
    };
    if request.agent.is_empty() {
        return refused(
            &args,
            "session.start",
            "AGENT_REQUIRED: give --agent claude|codex|copilot|gemini|generic".into(),
            "",
        );
    }
    match session::admit(&workspace, &request) {
        Ok(lease) => {
            let view = session::view(&lease);
            let mut lines = lease_lines(&view);
            lines.push(format!(
                "  stop it    crane session revoke {} --reason TEXT",
                lease.id
            ));
            finish(
                &args,
                Response::new(
                    "session.start",
                    Status::Ok,
                    format!(
                        "admitted {} for {} on {} ({})",
                        lease.id,
                        lease.agent,
                        lease.task,
                        lease.mode.name()
                    ),
                )
                .reasons(["SESSION_ADMITTED"])
                .reference("session", lease.id.clone())
                .data(view),
                &lines,
            )
        }
        Err(error) => refused(&args, "session.start", error, ""),
    }
}

/** 'status': the six-layer coverage of a session
 * Input
    - args: &[String] - [ID]
 * Output
    - Result<(), String>
*/
fn status(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let workspace = Workspace::locate()?;
    let state = State::load(&workspace)?;
    let value = report::status(
        &workspace,
        &state,
        args.positional.first().map(String::as_str),
    );
    let mut lines = Vec::new();
    if let Some(view) = value.get("session").filter(|view| !view.is_null()) {
        lines.extend(lease_lines(view));
    }
    lines.push("  Coverage".into());
    for row in value["coverage"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  {}. {:<30} {:<11} {}",
            row["layer"],
            row["name"].as_str().unwrap_or(""),
            row["status"].as_str().unwrap_or(""),
            row["reason"].as_str().unwrap_or("")
        ));
        if let Some(fix) = row["fix"].as_str().filter(|fix| !fix.is_empty()) {
            lines.push(format!("     {:<30} fix: {fix}", ""));
        }
    }
    for notice in value["notices"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  Blocked {}× {} ({}): {} · next: {}",
            notice["count"],
            notice["rule"].as_str().unwrap_or(""),
            notice["tool"].as_str().unwrap_or(""),
            notice["which_rule"].as_str().unwrap_or(""),
            notice["next"].as_str().unwrap_or("")
        ));
    }
    for item in value["pending_approvals"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  Waiting  {} {} {} · crane session approve {} --reason TEXT",
            item["op"].as_str().unwrap_or(""),
            item["tool"].as_str().unwrap_or(""),
            item["summary"].as_str().unwrap_or(""),
            item["op"].as_str().unwrap_or("")
        ));
    }
    for item in value["quarantine"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  Quarantined {} ({}) {} · crane session quarantine show {} --diff",
            item["id"].as_str().unwrap_or(""),
            item["state"].as_str().unwrap_or(""),
            item["rules"]
                .as_array()
                .map(|rules| rules
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default(),
            item["id"].as_str().unwrap_or("")
        ));
    }
    let summary = match (&value["enabled"], value["session"]["id"].as_str()) {
        (Value::Bool(false), _) => {
            "session protection is not enabled in this repository".to_string()
        }
        (_, Some(id)) => format!(
            "{id} is {}",
            value["session"]["state"].as_str().unwrap_or("")
        ),
        _ => "no protected session in this worktree".to_string(),
    };
    finish(
        &args,
        Response::new("session.status", Status::Ok, summary)
            .reasons([if value["enabled"] == true {
                "ENABLED"
            } else {
                "NOT_ENABLED"
            }])
            .data(value),
        &lines,
    )
}

/** 'list': the sessions of this repository on this machine
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn list(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let workspace = Workspace::locate()?;
    let leases = session::Leases::open(&workspace)?;
    let views = leases.list().iter().map(session::view).collect::<Vec<_>>();
    let lines = views
        .iter()
        .map(|view| {
            format!(
                "  {} {:<9} {:<8} {:<9} {} {}",
                view["id"].as_str().unwrap_or(""),
                view["state"].as_str().unwrap_or(""),
                view["agent"].as_str().unwrap_or(""),
                view["mode"].as_str().unwrap_or(""),
                view["task"].as_str().unwrap_or(""),
                view["assessment"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>();
    let tampered = leases.tampered();
    finish(
        &args,
        Response::new(
            "session.list",
            Status::Ok,
            format!("{} session(s)", views.len()),
        )
        .reasons(if tampered.is_empty() {
            vec!["LISTED"]
        } else {
            vec!["LISTED", "LEASE_TAMPERED"]
        })
        .data(json!({"sessions": views, "tampered": tampered})),
        &lines,
    )
}

/** 'capabilities': what each agent adapter can do, and what is installed here
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn capabilities(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &["no-versions"])?;
    let items = capability::installed(!args.flag("no-versions"));
    let mut lines = Vec::new();
    for item in &items {
        let capability = &item["capability"];
        lines.push(format!(
            "  {:<8} version {} · hooks {}",
            capability["agent"].as_str().unwrap_or(""),
            item["version"].as_str().unwrap_or("not installed"),
            if item["hooks_registered"] == true {
                "registered"
            } else {
                "not registered"
            }
        ));
        for field in [
            "pre_blocking",
            "post_events",
            "cancellation",
            "context",
            "approval",
            "limitations",
            "tested",
        ] {
            lines.push(format!(
                "    {field:<13} {}",
                capability[field].as_str().unwrap_or("")
            ));
        }
    }
    finish(
        &args,
        Response::new(
            "session.capabilities",
            Status::Ok,
            format!("{} adapters", items.len()),
        )
        .data(json!({"adapters": items})),
        &lines,
    )
}

/** 'renew', 'pause', 'resume', 'revoke'
 * Input
    - verb: &str - control
    - args: &[String] - ID --reason [--ttl]
 * Output
    - Result<(), String>
*/
fn control(verb: &str, args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason", "ttl"], &[])?;
    let command = format!("session.{verb}");
    let Some(id) = args.positional.first() else {
        return Err(format!(
            "usage: crane session {verb} ID --reason TEXT{}",
            if verb == "renew" { " --ttl 2h" } else { "" }
        ));
    };
    let workspace = Workspace::locate()?;
    let ttl = match args.value("ttl").map(|text| seconds(&text)).transpose() {
        Ok(ttl) => ttl,
        Err(error) => return refused(&args, &command, error, ""),
    };
    match session::control(
        &workspace,
        id,
        verb,
        &args.value("reason").unwrap_or_default(),
        ttl,
    ) {
        Ok(lease) => {
            let view = session::view(&lease);
            let lines = lease_lines(&view);
            finish(
                &args,
                Response::new(
                    &command,
                    Status::Ok,
                    format!(
                        "{} is {} (generation {})",
                        lease.id,
                        lease.state.name(),
                        lease.generation
                    ),
                )
                .reasons([format!(
                    "SESSION_{}",
                    match verb {
                        "pause" => "PAUSED",
                        "resume" => "RESUMED",
                        "revoke" => "REVOKED",
                        _ => "RENEWED",
                    }
                )])
                .data(view),
                &lines,
            )
        }
        Err(error) => refused(&args, &command, error, ""),
    }
}

/** 'close': assess the session's actual effect and end it
 * Input
    - args: &[String] - ID --reason
 * Output
    - Result<(), String>
*/
fn close(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["reason"], &[])?;
    let Some(id) = args.positional.first() else {
        return Err("usage: crane session close ID --reason TEXT".into());
    };
    let workspace = Workspace::locate()?;
    let reason = args.value("reason").unwrap_or_else(|| "done".into());
    match delta::close(&workspace, id, &reason) {
        Ok((lease, assessment)) => {
            let mut lines = vec![format!("  assessment {}", assessment.assessment)];
            for item in &assessment.delta {
                lines.push(format!(
                    "  {:<10} {} ({})",
                    item.status, item.path, item.attribution
                ));
            }
            for reason in assessment
                .reasons
                .iter()
                .chain(assessment.coverage_lost.iter())
            {
                lines.push(format!("  note       {reason}"));
            }
            let status = match assessment.assessment.as_str() {
                "COMPLIANT" => Status::Ok,
                "VIOLATION" => Status::Failed,
                // The same exit as 'crane verify': 4 needs a person's review, 5 unresolved
                "SUSPICIOUS" => Status::ApprovalRequired,
                _ => Status::Unresolved,
            };
            finish(
                &args,
                Response::new(
                    "session.close",
                    status,
                    format!("{} closed: {}", lease.id, assessment.assessment),
                )
                .reasons([format!("SESSION_{}", assessment.assessment)])
                .data(json!({"session": session::view(&lease), "assessment": assessment})),
                &lines,
            )
        }
        Err(error) => refused(&args, "session.close", error, ""),
    }
}

/** 'reconcile': settle operations whose outcome is uncertain
 * Input
    - args: &[String] - ID
 * Output
    - Result<(), String>
*/
fn reconcile(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let Some(id) = args.positional.first() else {
        return Err("usage: crane session reconcile ID".into());
    };
    let workspace = Workspace::locate()?;
    match delta::reconcile(&workspace, id) {
        Ok(settled) => {
            let lines = settled
                .iter()
                .map(|item| {
                    format!(
                        "  {} {}",
                        item["op"].as_str().unwrap_or(""),
                        item["execution"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>();
            finish(
                &args,
                Response::new(
                    "session.reconcile",
                    Status::Ok,
                    format!("{} operation(s) reconciled", settled.len()),
                )
                .reasons(["RECONCILED"])
                .data(json!({"settled": settled})),
                &lines,
            )
        }
        Err(error) => refused(&args, "session.reconcile", error, ""),
    }
}

/** 'approvals': operations waiting for an owner
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
fn approvals(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let workspace = Workspace::locate()?;
    let items = hook::pending_list(&workspace);
    let lines = items
        .iter()
        .map(|item| {
            format!(
                "  {} {} {} {} · crane session approve {} --reason TEXT",
                item["op"].as_str().unwrap_or(""),
                item["session"].as_str().unwrap_or(""),
                item["tool"].as_str().unwrap_or(""),
                item["summary"].as_str().unwrap_or(""),
                item["op"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>();
    finish(
        &args,
        Response::new(
            "session.approvals",
            Status::Ok,
            format!("{} waiting", items.len()),
        )
        .data(json!({"pending": items})),
        &lines,
    )
}

/** 'approve' and 'deny': an owner's decision on one exact operation
 * Input
    - args: &[String] - OP --reason
    - approve: bool - approve or deny
 * Output
    - Result<(), String>
*/
fn approve(args: &[String], approve: bool) -> Result<(), String> {
    let args = parse(args, &["reason"], &[])?;
    let command = if approve {
        "session.approve"
    } else {
        "session.deny"
    };
    let Some(op) = args.positional.first() else {
        return Err(format!(
            "usage: crane session {} OP --reason TEXT",
            if approve { "approve" } else { "deny" }
        ));
    };
    let workspace = Workspace::locate()?;
    match hook::approve(
        &workspace,
        op,
        approve,
        &args.value("reason").unwrap_or_default(),
    ) {
        Ok(approval) => finish(
            &args,
            Response::new(
                command,
                Status::Ok,
                format!(
                    "{op} {} until {}; it covers only this exact operation, once",
                    if approve { "approved" } else { "denied" },
                    approval["expires_at"]
                ),
            )
            .reasons([if approve {
                "OPERATION_APPROVED"
            } else {
                "OPERATION_DENIED"
            }])
            .data(approval),
            &[],
        ),
        Err(error) => refused(&args, command, error, ""),
    }
}

/** Split arguments at "--"
 * Input
    - args: &[String] - arguments
 * Output
    - (Vec<String>, Vec<String>) - before and after
*/
fn split_command(args: &[String]) -> (Vec<String>, Vec<String>) {
    match args.iter().position(|arg| arg == "--") {
        Some(index) => (args[..index].to_vec(), args[index + 1..].to_vec()),
        None => (args.to_vec(), Vec::new()),
    }
}

/** 'run': run a command as the session's isolated worker, then promote its verified patch
 * Input
    - args: &[String] - ID [--expose DIRS] [--no-promote] -- COMMAND
 * Output
    - Result<(), String>
*/
fn run(args: &[String]) -> Result<(), String> {
    let (options, program) = split_command(args);
    let args = parse(&options, &["expose"], &["no-promote"])?;
    let Some(id) = args.positional.first().cloned() else {
        return Err(
            "usage: crane session run ID [--expose DIR,DIR] [--no-promote] -- COMMAND ...".into(),
        );
    };
    if program.is_empty() {
        return Err("usage: crane session run ID -- COMMAND ...".into());
    }
    let workspace = Workspace::locate()?;
    let state = State::load(&workspace)?;
    let leases = session::Leases::open(&workspace)?;
    let dir = leases.dir.clone();
    let lease = match leases
        .get(&id)
        .and_then(|lease| session::effective(&workspace, &state, lease))
    {
        Ok(effective) => effective,
        Err(error) => return refused(&args, "session.run", error, ""),
    };
    if lease.lease.mode != Mode::Isolated {
        return refused(
            &args,
            "session.run",
            format!(
                "NOT_ISOLATED: {id} runs in {} mode; only an isolated session has a worker",
                lease.lease.mode.name()
            ),
            "start the session with --mode isolated",
        );
    }
    let health = sandbox::health(&dir);
    let backend = match (health.healthy, sandbox::backend()) {
        (true, Ok(backend)) => backend,
        _ => {
            return refused(
                &args,
                "session.run",
                format!("ISOLATION_UNAVAILABLE: {}", health.reason),
                &health.remediation,
            )
        }
    };
    let recorder = Recorder::open(&dir);
    let who = actor();
    let (checkout, grant, stale) = worker::prepare(&workspace, &dir, &lease.lease)?;
    if let Some(stale) = stale {
        let finding = worker::Finding {
            path: String::new(),
            decision: crate::telemetry::model::Decision::Deny,
            rule: "STALE_GENERATION".into(),
            reason:
                "work made under an older generation (before a pause or revocation) never promotes"
                    .into(),
        };
        let id = worker::quarantine(&dir, &lease.lease, &grant, &stale, &[finding], "stale")?;
        let _ = recorder.record(&who, "promotion.quarantined", json!({"session": lease.lease.id, "generation": lease.lease.generation, "quarantine": id, "rules": ["STALE_GENERATION"], "authorization": "QUARANTINE"}));
    }
    let command_digest = session::file_digest(program.join("\u{1f}").as_bytes());
    recorder.record(&who, "operation.dispatched", json!({"session": lease.lease.id, "generation": lease.lease.generation, "worker": grant.base, "command": command_digest, "mode": "isolated",
        "limits": lease.policy.isolation}))?;
    let expose = list_of(args.value("expose"))
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let confinement = sandbox::Confinement {
        checkout: checkout.clone(),
        limits: lease.policy.isolation.clone(),
        expose,
        env: vec![
            ("CRANE_SESSION".into(), lease.lease.id.clone()),
            (
                hook::WORKER_ENV.into(),
                format!("{}:{}", lease.lease.id, grant.generation),
            ),
        ],
    };
    let mut watch = sandbox::watch(&dir, &leases, &lease.lease);
    let ended = sandbox::run(
        sandbox::command(&backend, &confinement, &program),
        lease.policy.isolation.wall_seconds,
        &mut watch,
    )?;
    let execution = match (&ended.stopped, ended.exit) {
        (Some(_), _) => "PARTIAL",
        (None, Some(0)) => "SUCCESS",
        (None, Some(_)) => "FAILURE",
        (None, None) => "UNKNOWN",
    };
    let _ = recorder.record(&who, "worker.ended", json!({"session": lease.lease.id, "generation": lease.lease.generation, "execution": execution,
        "exit": ended.exit, "stopped": ended.stopped, "seconds": (ended.seconds * 10.0).round() / 10.0}));
    if let Some(reason) = &ended.stopped {
        let _ = recorder.record(&who, "session.contained", json!({"session": lease.lease.id, "generation": lease.lease.generation, "reason": reason}));
    }
    let mut lines = vec![format!(
        "  worker     exit {:?} after {:.1}s{}",
        ended.exit,
        ended.seconds,
        ended
            .stopped
            .as_ref()
            .map(|reason| format!(", stopped: {reason}"))
            .unwrap_or_default()
    )];
    for line in ended.stdout.lines().take(20) {
        lines.push(format!("  | {line}"));
    }
    for line in ended.stderr.lines().take(20) {
        lines.push(format!("  ! {line}"));
    }
    let promotion = if args.flag("no-promote") {
        None
    } else {
        Some(worker::promote(&workspace, &dir, &id, &who)?)
    };
    let (status, summary, codes) = match &promotion {
        // A worker that failed (for example a write the sandbox prevented) is reported as such,
        // apart from a patch that verification quarantined
        None if ended.exit != Some(0) => (Status::Failed, format!("the worker failed ({execution}); see its output; nothing was promoted"), vec!["WORKER_FAILED".to_string()]),
        None => (Status::Ok, format!("the worker ended ({execution}); its changes stay in the isolated checkout until 'crane session promote {id}'"), vec!["WORKER_ENDED".to_string()]),
        Some(promotion) if promotion.promoted => (Status::Ok, format!("promoted {} file(s) after verification (patch {})", promotion.files.len(), promotion.digest), vec!["PROMOTED".to_string()]),
        Some(promotion) if promotion.files.is_empty() => (Status::Ok, "the worker changed nothing".to_string(), vec!["NO_CHANGES".to_string()]),
        Some(promotion) => (Status::Denied, format!("promotion rejected: the patch is quarantined as {}", promotion.quarantine.clone().unwrap_or_default()),
            [vec!["QUARANTINED".to_string()], promotion.findings.iter().map(|finding| finding.rule.clone()).collect()].concat()),
    };
    if let Some(promotion) = &promotion {
        for finding in &promotion.findings {
            lines.push(format!(
                "  refused    {} {}: {}",
                finding.rule, finding.path, finding.reason
            ));
        }
        if let Some(id) = &promotion.quarantine {
            lines.push(format!(
                "  inspect    crane session quarantine show {id} --diff"
            ));
        }
    }
    finish(
        &args,
        Response::new("session.run", status, summary)
            .reasons(codes)
            .reference("session", id.clone())
            .data(json!({"worker": ended, "execution": execution, "promotion": promotion})),
        &lines,
    )
}

/** 'promote': verify and promote the worker's current patch
 * Input
    - args: &[String] - ID
 * Output
    - Result<(), String>
*/
fn promote(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &[])?;
    let Some(id) = args.positional.first() else {
        return Err("usage: crane session promote ID".into());
    };
    crate::trust::require_human("crane session promote")?;
    let workspace = Workspace::locate()?;
    let dir = session::dir(&workspace)?;
    let promotion = match worker::promote(&workspace, &dir, id, &actor()) {
        Ok(promotion) => promotion,
        Err(error) => return refused(&args, "session.promote", error, ""),
    };
    let lines = promotion
        .findings
        .iter()
        .map(|finding| {
            format!(
                "  refused    {} {}: {}",
                finding.rule, finding.path, finding.reason
            )
        })
        .collect::<Vec<_>>();
    let (status, summary, code) = if promotion.promoted {
        (
            Status::Ok,
            format!(
                "promoted {} file(s) (patch {})",
                promotion.files.len(),
                promotion.digest
            ),
            "PROMOTED",
        )
    } else if promotion.files.is_empty() {
        (Status::Ok, "nothing to promote".into(), "NO_CHANGES")
    } else {
        (
            Status::Denied,
            format!(
                "promotion rejected: quarantined as {}",
                promotion.quarantine.clone().unwrap_or_default()
            ),
            "QUARANTINED",
        )
    };
    let codes = [
        vec![code.to_string()],
        promotion
            .findings
            .iter()
            .map(|finding| finding.rule.clone())
            .collect(),
    ]
    .concat();
    finish(
        &args,
        Response::new("session.promote", status, summary)
            .reasons(codes)
            .data(json!(promotion)),
        &lines,
    )
}

/** 'quarantine': inspect, discard, or ask for review of a rejected patch
 * Input
    - args: &[String] - [list] | show QID [--diff] | discard QID --reason | review QID --reason
 * Output
    - Result<(), String>
*/
fn quarantine(args: &[String]) -> Result<(), String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let workspace = Workspace::locate()?;
    let dir = session::dir(&workspace)?;
    match words.as_slice() {
        [] | ["list", ..] => {
            let args = parse(
                args.get(usize::from(!words.is_empty())..)
                    .unwrap_or_default(),
                &[],
                &[],
            )?;
            let items = worker::quarantined(&dir);
            let lines = items
                .iter()
                .map(|item| {
                    format!(
                        "  {} {:<16} {} {}",
                        item["id"].as_str().unwrap_or(""),
                        item["state"].as_str().unwrap_or(""),
                        item["session"].as_str().unwrap_or(""),
                        item["findings"]
                            .as_array()
                            .map(|items| items
                                .iter()
                                .filter_map(|item| item["rule"].as_str())
                                .collect::<Vec<_>>()
                                .join(", "))
                            .unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>();
            finish(
                &args,
                Response::new(
                    "session.quarantine.list",
                    Status::Ok,
                    format!("{} quarantined patch(es)", items.len()),
                )
                .data(json!({"quarantine": items})),
                &lines,
            )
        }
        ["show", ..] => {
            let args = parse(&args[1..], &[], &["diff"])?;
            let Some(id) = args.positional.first() else {
                return Err("usage: crane session quarantine show QID [--diff]".into());
            };
            match worker::quarantine_item(&dir, id) {
                Ok((report, diff)) => {
                    let mut lines = report["findings"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|finding| {
                            format!(
                                "  {} {}: {}",
                                finding["rule"].as_str().unwrap_or(""),
                                finding["path"].as_str().unwrap_or(""),
                                finding["reason"].as_str().unwrap_or("")
                            )
                        })
                        .collect::<Vec<_>>();
                    if args.flag("diff") {
                        lines.extend(diff.lines().map(|line| format!("  {line}")));
                    }
                    let mut data = report.clone();
                    if args.flag("diff") {
                        data["diff"] = json!(diff);
                    }
                    finish(
                        &args,
                        Response::new(
                            "session.quarantine.show",
                            Status::Ok,
                            format!(
                                "{id}: {} ({})",
                                report["state"].as_str().unwrap_or(""),
                                report["stage"].as_str().unwrap_or("")
                            ),
                        )
                        .data(data),
                        &lines,
                    )
                }
                Err(error) => refused(&args, "session.quarantine.show", error, ""),
            }
        }
        [verb @ ("discard" | "review"), ..] => {
            let args = parse(&args[1..], &["reason"], &[])?;
            let command = format!("session.quarantine.{verb}");
            let Some(id) = args.positional.first() else {
                return Err(format!(
                    "usage: crane session quarantine {verb} QID --reason TEXT"
                ));
            };
            if let Err(error) =
                crate::trust::require_human(&format!("crane session quarantine {verb}"))
            {
                return refused(&args, &command, format!("HUMAN_REQUIRED: {error}"), "");
            }
            let reason = args.value("reason").unwrap_or_default();
            if reason.trim().is_empty() {
                return refused(
                    &args,
                    &command,
                    "REASON_REQUIRED: give --reason TEXT".into(),
                    "",
                );
            }
            let state = if *verb == "discard" {
                "discarded"
            } else {
                "review_requested"
            };
            match worker::set_quarantine(&dir, id, state, &actor(), &reason) {
                Ok(report) => {
                    let _ = Recorder::open(&dir).record(
                        &actor(),
                        &format!("quarantine.{state}"),
                        json!({"session": report["session"], "quarantine": id, "reason": reason}),
                    );
                    let lines = if *verb == "review" {
                        vec![format!(
                            "  review request for the owner: patch {} of {} (task {}), rules {}",
                            report["patch"].as_str().unwrap_or(""),
                            report["session"].as_str().unwrap_or(""),
                            report["task"].as_str().unwrap_or(""),
                            report["findings"]
                                .as_array()
                                .map(|items| items
                                    .iter()
                                    .filter_map(|item| item["rule"].as_str())
                                    .collect::<Vec<_>>()
                                    .join(", "))
                                .unwrap_or_default()
                        )]
                    } else {
                        vec!["  the isolated changes were discarded; the trusted checkout was never touched".into()]
                    };
                    finish(
                        &args,
                        Response::new(&command, Status::Ok, format!("{id} is {state}"))
                            .reasons([state.to_ascii_uppercase()])
                            .data(report),
                        &lines,
                    )
                }
                Err(error) => refused(&args, &command, error, ""),
            }
        }
        _ => Err(USAGE.into()),
    }
}

/** 'policy': author and sign the session protection policy
 * Input
    - args: &[String] - init | show | diff | approve | retire | disable
 * Output
    - Result<(), String>
*/
fn policy_command(args: &[String]) -> Result<(), String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let workspace = Workspace::locate()?;
    let state = State::load(&workspace)?;
    let tail = args.get(1..).unwrap_or_default();
    match words.first().copied() {
        Some("init") => {
            let args = parse(tail, &[], &["force"])?;
            match policy::init(&workspace, &state, args.flag("force")) {
                Ok((path, draft)) => finish(&args, Response::new("session.policy.init", Status::Ok, format!("wrote the draft {path} (no authority until an owner approves it)"))
                    .reasons(["DRAFTED"]).data(json!({"path": path, "policy": draft, "policy_version": policy::policy_version(&draft)})),
                    &[format!("  next: edit {path}, then 'crane session policy diff'")]),
                Err(error) => refused(&args, "session.policy.init", error, ""),
            }
        }
        Some("show") => {
            let args = parse(tail, &[], &[])?;
            let store = policy::Store::of(&state)?;
            let current = store.as_ref().and_then(|store| store.current().cloned());
            let lines = store
                .iter()
                .flat_map(|store| store.versions.iter())
                .map(|version| {
                    format!(
                        "  v{} {} {} by {} · {}",
                        version.version,
                        version.policy_version,
                        version.status,
                        version.approved_by,
                        version.reason
                    )
                })
                .collect::<Vec<_>>();
            finish(
                &args,
                Response::new(
                    "session.policy.show",
                    Status::Ok,
                    match &current {
                        Some(version) => format!(
                            "{} (v{}) is active; minimum mode {}",
                            version.policy_version,
                            version.version,
                            version.policy.minimum_mode.name()
                        ),
                        None if store.is_some() => "no policy version is active (retired)".into(),
                        None => "session protection is not enabled".into(),
                    },
                )
                .reasons([if current.is_some() {
                    "ACTIVE"
                } else if store.is_some() {
                    "RETIRED"
                } else {
                    "NOT_ENABLED"
                }])
                .data(json!({"store": store, "active": current})),
                &lines,
            )
        }
        Some("diff") => {
            let args = parse(tail, &[], &[])?;
            match policy::diff(&workspace, &state) {
                Ok(diff) => {
                    let mut lines = diff["changes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|change| {
                            format!(
                                "  {:<18} {} → {} ({})",
                                change["field"].as_str().unwrap_or(""),
                                change["from"],
                                change["to"],
                                change["effect"].as_str().unwrap_or("")
                            )
                        })
                        .collect::<Vec<_>>();
                    lines.extend(
                        diff["problems"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .map(|problem| format!("  problem   {problem}")),
                    );
                    lines.push(format!(
                        "  approve with: crane session policy approve --confirm {} --reason TEXT",
                        diff["policy_version"].as_str().unwrap_or("")
                    ));
                    finish(
                        &args,
                        Response::new(
                            "session.policy.diff",
                            Status::Ok,
                            format!("draft {}", diff["policy_version"].as_str().unwrap_or("")),
                        )
                        .data(diff),
                        &lines,
                    )
                }
                Err(error) => refused(&args, "session.policy.diff", error, ""),
            }
        }
        Some("approve") => {
            let args = parse(tail, &["confirm", "reason"], &["reactivate"])?;
            match policy::approve(&workspace, &args.value("confirm").unwrap_or_default(), &args.value("reason").unwrap_or_default(), args.flag("reactivate")) {
                Ok(version) => finish(&args, Response::new("session.policy.approve", Status::Ok, format!("signed {} as version {}; it applies to new sessions now and tightens running ones", version.policy_version, version.version))
                    .reasons(["POLICY_APPROVED"]).data(json!(version)), &[]),
                Err(error) => refused(&args, "session.policy.approve", error, ""),
            }
        }
        Some("retire") => {
            let args = parse(tail, &["reason"], &[])?;
            match policy::retire(&workspace, &args.value("reason").unwrap_or_default()) {
                Ok(version) => finish(&args, Response::new("session.policy.retire", Status::Ok, format!("{version} is retired; every session under it stops and no new session is admitted")).reasons(["POLICY_RETIRED"]), &[]),
                Err(error) => refused(&args, "session.policy.retire", error, ""),
            }
        }
        Some("disable") => {
            let args = parse(tail, &["reason"], &[])?;
            match policy::disable(&workspace, &args.value("reason").unwrap_or_default()) {
                Ok(count) => finish(&args, Response::new("session.policy.disable", Status::Ok, format!("session protection is off; .crane/protection.json is removed ({count} version(s) stay in git history and the audit log)")).reasons(["PROTECTION_DISABLED"]), &[]),
                Err(error) => refused(&args, "session.policy.disable", error, ""),
            }
        }
        _ => Err(USAGE.into()),
    }
}

/** A percentile of sorted samples
 * Input
    - samples: &[f64] - sorted
    - percent: f64 - 50 or 95
 * Output
    - f64
*/
fn percentile(samples: &[f64], percent: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let index = ((percent / 100.0) * (samples.len() - 1) as f64).round() as usize;
    samples[index.min(samples.len() - 1)]
}

/** 'bench': latency of the local pre-check, separately from sandbox startup and verification
 * Input
    - args: &[String] - [--runs N]
 * Output
    - Result<(), String>
*/
fn bench(args: &[String]) -> Result<(), String> {
    let args = parse(args, &["runs"], &[])?;
    let runs = args
        .value("runs")
        .and_then(|text| text.parse::<usize>().ok())
        .unwrap_or(50)
        .clamp(5, 1000);
    let workspace = Workspace::locate()?;
    let state = State::load(&workspace)?;
    let boundary = crate::scope::Boundary::load(workspace.clone())?;
    let guard = boundary.guard(&state.config.autonomy.mode);
    let target = crate::platform::git::list_files(&workspace.root)?
        .into_iter()
        .find(|path| !path.starts_with(".crane/"))
        .unwrap_or_else(|| "README.md".into());
    let action = crate::hooks::action::AgentAction {
        tool: "Edit".into(),
        operation: crate::hooks::action::Operation::Write,
        files: vec![crate::hooks::action::FileChange {
            path: workspace.root.join(&target).to_string_lossy().to_string(),
            proposed: crate::hooks::action::Proposed::Content("bench\n".into()),
        }],
        reads: Vec::new(),
        command: None,
        arguments: Vec::new(),
        digest: "bench".repeat(13),
    };
    let mut guard_ms = Vec::new();
    let mut protection_ms = Vec::new();
    for _ in 0..runs {
        let started = std::time::Instant::now();
        let decided = guard.decide(&action);
        guard_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        let started = std::time::Instant::now();
        // Read-only path of the protection layer: lease lookup, policy check, normalization
        let lease = session::for_agent(&workspace, "claude").ok().flatten();
        let _ = session::active_policy(&workspace, &state);
        let _ = hook::normalize(
            &workspace,
            lease.as_ref(),
            "claude",
            &action,
            &|raw| guard.relative(raw),
            &decided.network,
        );
        protection_ms.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    guard_ms.sort_by(f64::total_cmp);
    protection_ms.sort_by(f64::total_cmp);
    let dir = session::dir(&workspace)?;
    let sandbox_ms = match (sandbox::health(&dir).healthy, sandbox::backend()) {
        (true, Ok(backend)) => {
            let temporary =
                std::env::temp_dir().join(format!("crane-bench-{}", crate::platform::now_unix()));
            std::fs::create_dir_all(&temporary).map_err(|error| error.to_string())?;
            let confinement = sandbox::Confinement {
                checkout: temporary.clone(),
                limits: Default::default(),
                expose: Vec::new(),
                env: Vec::new(),
            };
            let mut samples = Vec::new();
            for _ in 0..runs.min(20) {
                let ended = sandbox::run(
                    sandbox::command(&backend, &confinement, &["/bin/true".to_string()]),
                    30,
                    &mut || None,
                )?;
                samples.push(ended.seconds * 1000.0);
            }
            let _ = std::fs::remove_dir_all(temporary);
            samples.sort_by(f64::total_cmp);
            json!({"p50_ms": percentile(&samples, 50.0), "p95_ms": percentile(&samples, 95.0), "runs": samples.len()})
        }
        _ => json!({"unavailable": sandbox::health(&dir).reason}),
    };
    let data = json!({
        "runs": runs,
        "local_precheck": {"guard": {"p50_ms": percentile(&guard_ms, 50.0), "p95_ms": percentile(&guard_ms, 95.0)},
            "protection": {"p50_ms": percentile(&protection_ms, 50.0), "p95_ms": percentile(&protection_ms, 95.0)}},
        "sandbox_startup": sandbox_ms,
        "network": "none: the pre-check makes no network call (status uploads are asynchronous)",
    });
    let lines = vec![
        format!(
            "  guard pre-check      p50 {:.2} ms · p95 {:.2} ms",
            percentile(&guard_ms, 50.0),
            percentile(&guard_ms, 95.0)
        ),
        format!(
            "  protection pre-check p50 {:.2} ms · p95 {:.2} ms",
            percentile(&protection_ms, 50.0),
            percentile(&protection_ms, 95.0)
        ),
        format!("  sandbox startup      {}", data["sandbox_startup"]),
    ];
    finish(
        &args,
        Response::new("session.bench", Status::Ok, format!("{runs} runs")).data(data),
        &lines,
    )
}

/** 'crane doctor': check what session protection needs on this machine, actively testing the
 * isolation controls on an inert fixture
 * Input
    - args: &[String] - options
 * Output
    - Result<(), String>
*/
pub(crate) fn doctor(args: &[String]) -> Result<(), String> {
    let args = parse(args, &[], &["no-versions"])?;
    let workspace = Workspace::locate()?;
    let state = State::load(&workspace)?;
    let trust = workspace.trust()?;
    let dir = session::dir(&workspace)?;
    let health = sandbox::self_test(&dir, &trust.home);
    let policy = session::active_policy(&workspace, &state);
    let evidence = Recorder::open(&dir).verify();
    let adapters = capability::installed(!args.flag("no-versions"));
    let mut lines = vec![
        format!(
            "  policy     {}",
            match &policy {
                Ok(Some((_, version))) => format!(
                    "{} active (minimum {})",
                    version.policy_version,
                    version.policy.minimum_mode.name()
                ),
                Ok(None) => "not enabled".into(),
                Err(error) => error.clone(),
            }
        ),
        format!(
            "  isolation  {} {} on {}: {}",
            health.backend, health.version, health.platform, health.reason
        ),
    ];
    for check in &health.checks {
        lines.push(format!(
            "    {} {} ({})",
            if check.ok { "✓" } else { "✗" },
            check.control,
            check.detail
        ));
    }
    if !health.remediation.is_empty() {
        lines.push(format!("    fix: {}", health.remediation));
    }
    lines.push(format!(
        "  evidence   {} entries, {}",
        evidence.entries,
        if evidence.ok {
            "verifies".to_string()
        } else {
            evidence
                .findings
                .iter()
                .filter_map(|item| item["code"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    ));
    for item in &adapters {
        lines.push(format!(
            "  adapter    {:<8} {} · hooks {}",
            item["capability"]["agent"].as_str().unwrap_or(""),
            item["version"].as_str().unwrap_or("not installed"),
            if item["hooks_registered"] == true {
                "registered"
            } else {
                "not registered"
            }
        ));
    }
    let codes = [
        if health.healthy {
            "ISOLATION_HEALTHY"
        } else {
            "ISOLATION_UNAVAILABLE"
        },
        if evidence.ok {
            "EVIDENCE_OK"
        } else {
            "EVIDENCE_BROKEN"
        },
    ];
    finish(&args, Response::new("doctor", if health.healthy { Status::Ok } else { Status::Unresolved }, if health.healthy { "isolation is healthy on this machine".to_string() } else { format!("isolated mode is unavailable here: {}", health.reason) })
        .reasons(codes).data(json!({"isolation": health, "evidence": evidence, "adapters": adapters, "policy": policy.as_ref().ok().and_then(|found| found.as_ref()).map(|(_, version)| version.policy_version.clone())})), &lines)
}

/** 'crane verify': the independent verifier (deterministic JSON: the verdict itself)
 * Input
    - args: &[String] - --base --head [--evidence FILES] [--require-evidence] [--report FILE] [--markdown FILE]
 * Output
    - Result<(), String>
*/
pub(crate) fn verify(args: &[String]) -> Result<(), String> {
    let args = parse(
        args,
        &["base", "head", "evidence", "report", "markdown"],
        &["require-evidence"],
    )?;
    let (Some(base), Some(head)) = (args.value("base"), args.value("head")) else {
        return Err("usage: crane verify --base REF --head REF [--evidence FILE,FILE] [--require-evidence] [--report FILE] [--markdown FILE] [--format json]".into());
    };
    let workspace = Workspace::locate()?;
    let request = verifier::Request {
        base,
        head,
        evidence: list_of(args.value("evidence"))
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .collect(),
        require_evidence: args.flag("require-evidence"),
        no_candidate_code: false,
    };
    let verdict = verifier::verify(&workspace, &request)?;
    let text = serde_json::to_string_pretty(&verdict).map_err(|error| error.to_string())?;
    if let Some(path) = args.value("report") {
        crate::platform::files::write_atomic(
            std::path::Path::new(&path),
            format!("{text}\n").as_bytes(),
        )?;
    }
    if let Some(path) = args.value("markdown") {
        crate::platform::files::write_atomic(
            std::path::Path::new(&path),
            verifier::markdown(&verdict).as_bytes(),
        )?;
    }
    if let Ok(dir) = session::dir(&workspace) {
        let _ = crate::platform::files::write_atomic(
            &dir.join("verdicts").join("last.json"),
            text.as_bytes(),
        );
        let _ = Recorder::open(&dir).record("crane verify", "independently_assessed", json!({"session": "", "base": verdict.subject["base"], "head": verdict.subject["head"],
            "tree": verdict.subject["tree"], "assessment": verdict.assessment, "policy_digest": verdict.subject["policy_digest"]}));
    }
    if crate::cli::protocol::wants_json(&args)? {
        println!("{text}");
    } else {
        println!("Crane verify: {}", verdict.assessment);
        for check in &verdict.checks {
            println!(
                "  {:<22} {:<14} {}",
                check.id,
                check.status,
                check
                    .findings
                    .iter()
                    .map(|item| format!(
                        "{}{}",
                        item["code"].as_str().unwrap_or(""),
                        item["path"]
                            .as_str()
                            .map(|path| format!(" ({path})"))
                            .unwrap_or_default()
                    ))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
        }
        for limitation in &verdict.limitations {
            println!("  limitation: {limitation}");
        }
    }
    match verdict.exit_code() {
        0 => Ok(()),
        code => Err(crate::cli::protocol::exit_error(
            code,
            &format!("verdict {}", verdict.assessment),
        )),
    }
}

/** 'crane evidence': verify, show, or export the evidence chain
 * Input
    - args: &[String] - verify | show [--session ID] | export --session ID [--out FILE]
 * Output
    - Result<(), String>
*/
pub(crate) fn evidence(args: &[String]) -> Result<(), String> {
    let words = args.iter().map(String::as_str).collect::<Vec<_>>();
    let workspace = Workspace::locate()?;
    let dir = session::dir(&workspace)?;
    let recorder = Recorder::open(&dir);
    let tail = args.get(1..).unwrap_or_default();
    match words.first().copied() {
        Some("verify") => {
            let args = parse(tail, &["file"], &[])?;
            let verification = match args.value("file") {
                Some(file) => {
                    let bundle: Value = serde_json::from_slice(&std::fs::read(&file).map_err(|error| format!("{file}: {error}"))?).map_err(|error| format!("{file}: {error}"))?;
                    let entries: Vec<crate::governance::audit::Entry> = serde_json::from_value(bundle["entries"].clone()).unwrap_or_default();
                    let checkpoint = serde_json::from_value(bundle["checkpoint"].clone()).ok();
                    crate::protection::evidence::verify_entries(&entries, checkpoint, None)
                }
                None => recorder.verify(),
            };
            let lines = verification.findings.iter().map(|item| format!("  {} {}", item["code"].as_str().unwrap_or(""), item["message"].as_str().unwrap_or(""))).collect::<Vec<_>>();
            let codes = if verification.ok { vec!["EVIDENCE_OK".to_string()] } else { verification.findings.iter().filter_map(|item| item["code"].as_str().map(str::to_string)).collect() };
            let summary = format!("{} entries; {} (anchored {})", verification.entries, if verification.ok { "the chain and checkpoint verify" } else { "the evidence does not verify" }, verification.anchored);
            finish(&args, Response::new("evidence.verify", if verification.ok { Status::Passed } else { Status::Failed }, summary).reasons(codes).data(json!(verification)), &lines)
        }
        Some("show") => {
            let args = parse(tail, &["session"], &[])?;
            let entries = match args.value("session") {
                Some(id) => recorder.session(&id)?,
                None => recorder.entries()?,
            };
            let lines = entries.iter().map(|entry| format!("  {:>4} {:<30} {} {}", entry.seq, entry.action, entry.detail["session"].as_str().unwrap_or(""),
                entry.detail["op"].as_str().or(entry.detail["quarantine"].as_str()).unwrap_or(""))).collect::<Vec<_>>();
            finish(&args, Response::new("evidence.show", Status::Ok, format!("{} event(s)", entries.len())).data(json!({"entries": entries})), &lines)
        }
        Some("export") => {
            let args = parse(tail, &["session", "out"], &[])?;
            let Some(id) = args.value("session") else { return Err("usage: crane evidence export --session ID [--out FILE]".into()) };
            if let Err(error) = crate::trust::require_human("crane evidence export") {
                return refused(&args, "evidence.export", format!("HUMAN_REQUIRED: {error}"), "");
            }
            match crate::protection::evidence::export(&recorder, &id) {
                Ok(bundle) => {
                    let text = serde_json::to_string_pretty(&bundle).map_err(|error| error.to_string())?;
                    if let Some(out) = args.value("out") {
                        crate::platform::files::write_atomic(std::path::Path::new(&out), format!("{text}\n").as_bytes())?;
                    }
                    finish(&args, Response::new("evidence.export", Status::Ok, format!("exported {} entries of {id}{}", bundle["entries"].as_array().map_or(0, Vec::len),
                        args.value("out").map(|out| format!(" to {out}")).unwrap_or_default())).reasons(["EXPORTED"]).data(if args.value("out").is_some() { json!({"session": id}) } else { bundle }), &[])
                }
                Err(error) => refused(&args, "evidence.export", error, ""),
            }
        }
        _ => Err("usage: crane evidence verify [--file BUNDLE] | show [--session ID] | export --session ID [--out FILE]".into()),
    }
}
