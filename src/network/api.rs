// Request bodies built from command options, and the plain-text rendering of broker answers. The
// CLI ('crane message', 'crane inbox') and the agents' channel ('crane-request inbox|send|reply|…')
// build and render through these functions, so text and JSON always describe the same result.

use serde_json::{json, Value};

use super::broker::Refusal;
use crate::cli::args::Args;
use crate::governance::workspace::Workspace;

/** Options every message command takes */
pub(crate) const SEND_KEYS: &[&str] = &[
    "as",
    "to",
    "kind",
    "run",
    "thread",
    "causation",
    "task",
    "revision",
    "patch",
    "artifact",
    "question",
    "summary",
    "due",
    "ttl",
    "key",
    "payload",
    "anchors",
    "zones",
    "flows",
    "requires",
    "broker",
    "format",
    "request-id",
    "from",
    "tenant",
];

/** Options of a reply */
pub(crate) const REPLY_KEYS: &[&str] = &[
    "as",
    "kind",
    "verdict",
    "finding",
    "evidence",
    "digest",
    "lease",
    "key",
    "payload",
    "broker",
    "format",
    "request-id",
    "command",
    "exit-code",
    "output-digest",
];

/** Split a comma list
 * Input
    - value: Option<String> - list
 * Output
    - Vec<String>
*/
fn list(value: Option<String>) -> Vec<String> {
    value
        .map(|text| {
            text.split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/** The body of a send, from options; the sender is never taken from them (a --from or --tenant
 * given here is forwarded only so the broker can refuse or ignore it visibly)
 * Input
    - workspace: &Workspace - repository (patch files are read relative to it)
    - args: &Args - options
 * Output
    - Result<Value, String>
*/
pub(crate) fn send_body(workspace: &Workspace, args: &Args) -> Result<Value, String> {
    let to = args
        .value("to")
        .ok_or("name the recipient with --to NODE")?;
    let kind = args
        .value("kind")
        .unwrap_or_else(|| "inspection.request".into());
    let mut payload = match args.value("payload") {
        Some(text) => serde_json::from_str::<Value>(&text)
            .map_err(|error| format!("--payload is not JSON: {error}"))?,
        None => json!({}),
    };
    if let Some(question) = args.value("question") {
        payload["question"] = json!(question);
    }
    if let Some(summary) = args.value("summary") {
        payload["summary"] = json!(summary);
    }
    if let Some(due) = args.value("due") {
        let seconds = due
            .parse::<u64>()
            .map_err(|_| "--due takes minutes from now")?;
        payload["due_at"] = json!(crate::platform::now_unix() + seconds * 60);
    }
    let requires = list(args.value("requires"));
    if !requires.is_empty() {
        payload["requires_evidence"] = json!(requires);
    }
    let mut body = json!({
        "to": to, "kind": kind, "payload": payload,
        "subject": {"revision": args.value("revision").unwrap_or_default(), "anchors": list(args.value("anchors")), "zones": list(args.value("zones")), "flows": list(args.value("flows"))},
    });
    for (key, field) in [
        ("run", "correlation_id"),
        ("thread", "thread_id"),
        ("causation", "causation_id"),
        ("task", "task_id"),
        ("from", "from"),
        ("tenant", "tenant_id"),
    ] {
        if let Some(value) = args.value(key) {
            body[field] = json!(value);
        }
    }
    if let Some(ttl) = args.value("ttl") {
        body["ttl_seconds"] = json!(ttl.parse::<u64>().map_err(|_| "--ttl takes seconds")?);
    }
    if let Some(reference) = args.value("artifact") {
        body["subject"]["artifact_ref"] = json!(reference);
    }
    if let Some(patch) = args.value("patch") {
        let path = workspace.root.join(&patch);
        let path = if path.is_file() {
            path
        } else {
            std::path::PathBuf::from(&patch)
        };
        let content = std::fs::read_to_string(&path)
            .map_err(|error| format!("could not read {patch}: {error}"))?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("patch.diff")
            .to_string();
        let media_type = if name.ends_with(".json") {
            "application/json"
        } else if name.ends_with(".diff") || name.ends_with(".patch") || content.contains("\n@@") {
            "text/x-diff"
        } else {
            "text/plain"
        };
        body["attachment"] = json!({"name": name, "media_type": media_type, "content": content});
    }
    let key = args.value("key").unwrap_or_else(|| {
        // A stable default: the same request for the same content gets the same key
        let seed = json!({"to": body["to"], "kind": body["kind"], "subject": body["subject"], "payload": body["payload"], "run": body["correlation_id"], "attachment": body["attachment"]["content"]});
        format!("auto:{}", &crate::trust::crypto::digest_json("network/key/v1", &seed)[..24])
    });
    body["idempotency_key"] = json!(key);
    Ok(body)
}

/** The body of a reply, from options
 * Input
    - id: &str - the request being answered
    - args: &Args - options
 * Output
    - Result<Value, String>
*/
pub(crate) fn reply_body(id: &str, args: &Args) -> Result<Value, String> {
    let kind = args
        .value("kind")
        .unwrap_or_else(|| "inspection.result".into());
    let mut payload = match args.value("payload") {
        Some(text) => serde_json::from_str::<Value>(&text)
            .map_err(|error| format!("--payload is not JSON: {error}"))?,
        None => json!({}),
    };
    if let Some(verdict) = args.value("verdict") {
        payload["verdict"] = json!(verdict);
    }
    if let Some(digest) = args.value("digest") {
        payload["reviewed_digest"] = json!(digest);
    }
    if let Some(finding) = args.value("finding") {
        let findings = finding
            .split(" | ")
            .map(|summary| json!({"summary": summary.trim()}))
            .collect::<Vec<_>>();
        payload["findings"] = json!(findings);
    }
    let mut evidence = list(args.value("evidence"))
        .into_iter()
        .map(|item| {
            let (kind, reference) = item.split_once(':').unwrap_or((item.as_str(), ""));
            json!({"kind": kind, "ref": reference})
        })
        .collect::<Vec<_>>();
    if let Some(command) = args.value("command") {
        let exit = args
            .value("exit-code")
            .and_then(|code| code.parse::<i64>().ok())
            .unwrap_or(-1);
        evidence.retain(|item| item["kind"] != json!("suite"));
        evidence.push(json!({"kind": "suite", "command": command, "exit_code": exit, "output_digest": args.value("output-digest")}));
    }
    if !evidence.is_empty() {
        payload["evidence"] = json!(evidence);
    }
    let lease = args
        .value("lease")
        .map(|lease| {
            lease
                .parse::<u64>()
                .map_err(|_| "--lease takes the generation number accept returned")
        })
        .transpose()?;
    let mut body = json!({"message_id": id, "kind": kind, "payload": payload, "lease": lease});
    if let Some(key) = args.value("key") {
        body["idempotency_key"] = json!(key);
    }
    Ok(body)
}

/** Text for a refusal: a minimal reason and the allowed next action
 * Input
    - refusal: &Refusal - refusal
 * Output
    - String
*/
pub(crate) fn refusal_text(refusal: &Refusal) -> String {
    if refusal.next.is_empty() {
        format!("{}: {}", refusal.code, refusal.message)
    } else {
        format!(
            "{}: {}\nNext: {}",
            refusal.code, refusal.message, refusal.next
        )
    }
}

/** One line for a message in an inbox or thread
 * Input
    - item: &Value - message view
 * Output
    - String
*/
pub(crate) fn message_line(item: &Value) -> String {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
    let subject = &item["subject"];
    let mut extra = Vec::new();
    if let Some(revision) = subject["revision"]
        .as_str()
        .filter(|revision| !revision.is_empty())
    {
        extra.push(format!("revision {revision}"));
    }
    if let Some(reference) = subject["artifact_ref"].as_str() {
        let digest = subject["digest"].as_str().unwrap_or_default();
        extra.push(format!("{reference} ({})", &digest[..digest.len().min(16)]));
    }
    if let Some(verdict) = item["payload"]["verdict"].as_str() {
        extra.push(format!("verdict {verdict}"));
    }
    if let Some(question) = item["payload"]["question"].as_str() {
        extra.push(format!("\"{question}\""));
    }
    if item["redelivery"] == json!(true) {
        extra.push(format!("redelivery {}", item["attempts"]));
    }
    format!(
        "{} {} {} -> {} [{}] run {} {}{}",
        text("message_id"),
        text("kind"),
        text("from"),
        text("to"),
        item["state"].as_str().unwrap_or_default(),
        text("run"),
        text("thread_id"),
        if extra.is_empty() {
            String::new()
        } else {
            format!(" · {}", extra.join(" · "))
        }
    )
}

/** Plain text of an inbox answer
 * Input
    - result: &Value - inbox result
 * Output
    - Vec<String>
*/
pub(crate) fn inbox_lines(result: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let delivered = result["delivered"].as_array().cloned().unwrap_or_default();
    let open = result["open"].as_array().cloned().unwrap_or_default();
    if result["backpressure"] == json!(true) {
        lines.push(format!("Backpressure: {} accepted requests are unfinished; finish one before new requests are delivered.", result["in_flight"]));
    }
    if open.is_empty() {
        lines.push("Nothing is waiting.".into());
    }
    for item in &open {
        let fresh = delivered
            .iter()
            .any(|delivered| delivered["message_id"] == item["message_id"]);
        lines.push(format!(
            "{}{}",
            if fresh { "new  " } else { "     " },
            message_line(item)
        ));
    }
    lines
}

/** Plain text of a run inspection
 * Input
    - result: &Value - run view
 * Output
    - Vec<String>
*/
pub(crate) fn run_lines(result: &Value) -> Vec<String> {
    let run = &result["run"];
    let mut lines = vec![format!(
        "{} task {} · {} · hops {}/{} · revision {}{}",
        run["id"].as_str().unwrap_or_default(),
        run["task_id"].as_str().unwrap_or_default(),
        run["state"].as_str().unwrap_or_default(),
        run["hops_used"],
        result["limits"]["max_hops"],
        run["revision"].as_str().unwrap_or("-"),
        run["reason"]
            .as_str()
            .map(|reason| format!(" · {reason}"))
            .unwrap_or_default()
    )];
    lines.push("Handoff:".into());
    for step in result["handoff"].as_array().into_iter().flatten() {
        let verdict = step["verdict"]
            .as_str()
            .map(|verdict| format!(" verdict {verdict}"))
            .unwrap_or_default();
        let fetched = step["fetched"]
            .as_array()
            .filter(|items| !items.is_empty())
            .map(|items| {
                format!(
                    " · fetched {}",
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .unwrap_or_default();
        lines.push(format!(
            "  {} {} -> {} {} revision {}{} [{}]{}",
            step["message_id"].as_str().unwrap_or_default(),
            step["from"].as_str().unwrap_or_default(),
            step["to"].as_str().unwrap_or_default(),
            step["kind"].as_str().unwrap_or_default(),
            step["revision"].as_str().unwrap_or("-"),
            verdict,
            step["state"].as_str().unwrap_or_default(),
            fetched
        ));
    }
    for gate in result["gates"].as_array().into_iter().flatten() {
        lines.push(format!(
            "Gate {} for {}: {} ({} of {} {}){}",
            gate["join"].as_str().unwrap_or_default(),
            gate["node"].as_str().unwrap_or_default(),
            if gate["satisfied"] == json!(true) {
                "satisfied"
            } else if gate["unsatisfiable"] == json!(true) {
                "unsatisfiable"
            } else {
                "waiting"
            },
            gate["counted"].as_array().map_or(0, Vec::len),
            gate["needed"],
            gate["verdict"].as_str().unwrap_or_default(),
            gate["duplicates"]
                .as_array()
                .filter(|items| !items.is_empty())
                .map(|items| format!(
                    "; duplicate votes counted once: {}",
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
                .unwrap_or_default()
        ));
    }
    for item in result["loops"].as_array().into_iter().flatten() {
        lines.push(format!(
            "Loop {} {} -> {}: {}/{} {} (exit {})",
            item["edge"].as_str().unwrap_or_default(),
            item["from"].as_str().unwrap_or_default(),
            item["to"].as_str().unwrap_or_default(),
            item["used"],
            item["max"],
            item["counts"].as_str().unwrap_or_default(),
            item["exit"].as_str().unwrap_or_default()
        ));
    }
    lines.push("Decisions:".into());
    for decision in result["decisions"].as_array().into_iter().flatten() {
        lines.push(format!(
            "  {} {} {} {} {}: {}",
            decision["id"].as_str().unwrap_or_default(),
            decision["node"].as_str().unwrap_or_default(),
            decision["operation"].as_str().unwrap_or_default(),
            decision["decision"].as_str().unwrap_or_default(),
            decision["reasons"]
                .as_array()
                .map(|codes| codes
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(","))
                .unwrap_or_default(),
            decision["explanation"].as_str().unwrap_or_default()
        ));
    }
    if result["chain"]["ok"] != json!(true) {
        lines.push(format!(
            "Decision log chain is broken: {}",
            result["chain"]["error"].as_str().unwrap_or_default()
        ));
    }
    lines
}
