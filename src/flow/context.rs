// Reviewed context is guidance, never permission. Required items add a retrieval
// prerequisite for edits. Model routing and zone enforcement remain independent.

use super::model::ContextKind;
use std::collections::BTreeSet;
use std::path::Path;

// A signed passage is the authoritative reading. Never fetch mutable URLs from hooks.
pub(crate) fn validate_attachment(
    kind: ContextKind,
    required: bool,
    value: &str,
    file: Option<&str>,
    excerpt: Option<&str>,
) -> Result<(), String> {
    if !required {
        return if excerpt.is_some() {
            Err("--excerpt needs --required".into())
        } else {
            Ok(())
        };
    }
    if kind == ContextKind::Link {
        let url = url::Url::parse(value.trim()).map_err(|_| "expected a reviewed HTTPS link")?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || value.chars().any(char::is_whitespace)
        {
            return Err("provide a reviewed HTTPS link without embedded credentials".into());
        }
    }
    if kind == ContextKind::File && file.is_none_or(|v| v.is_empty()) {
        return Err("choose a repository file".into());
    }
    if matches!(kind, ContextKind::File | ContextKind::Link) {
        if excerpt.is_none_or(|v| v.trim().is_empty()) {
            return Err(
                "provide the reviewed passage with --excerpt, or --extract for local files".into(),
            );
        }
    } else if value.trim().is_empty() || excerpt.is_some() {
        return Err("provide required text using --value".into());
    }
    Ok(())
}

// A receipt is scoped to one session, agent, flow and exact set of signed readings.
pub(crate) fn receipt(
    runtime: &Path,
    book: &FlowBook,
    id: &str,
    session: &str,
    agent: &str,
) -> Option<(std::path::PathBuf, String)> {
    let required = book
        .flows
        .get(id)?
        .context
        .iter()
        .filter(|item| item.required)
        .collect::<Vec<_>>();
    if required.is_empty() {
        return None;
    }
    let key =
        crate::trust::crypto::digest_json("flow.reader", &serde_json::json!([session, agent, id]));
    let version = crate::trust::crypto::digest_json("flow.reading", &serde_json::json!(required));
    Some((
        runtime.join(format!("flow-read-{}.txt", &key[..32])),
        version,
    ))
}

use super::model::{route, tag_of, FlowBook, Priority};
use crate::governance::zones::Governance;

/** Longest text of one context item shown with a tool call (characters) */
const ITEM_SHOWN: usize = 400;

/** Cut a text to a length, marking the cut
 * Input
    - text: &str - text
    - limit: usize - most characters
 * Output
    - String
*/
fn cut(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(limit).collect::<String>())
    }
}

/** The routing line of a flow
 * Input
    - book: &FlowBook - flow knowledge
    - priority: Priority - its priority
    - model: Option<&str> - the model working now
 * Output
    - String
*/
fn routing_line(book: &FlowBook, priority: Priority, model: Option<&str>) -> String {
    let (tags, chosen) = route(book, priority, None);
    let tags_text = tags
        .iter()
        .map(|tag| tag.name())
        .collect::<Vec<_>>()
        .join(", ");
    let current = model.map(|model| match tag_of(book, model) {
        Some(tag) if tags.contains(&tag) => {
            format!("; {model} is tagged {}, allowed", tag.name())
        }
        Some(tag) => format!("; {model} is tagged {}, not one of these", tag.name()),
        None => format!("; {model} has no tag in the organization's model list"),
    });
    format!(
        "Priority {}: model tags {tags_text}{}{}",
        priority.name(),
        chosen
            .map(|entry| format!(" (routed to {} by {})", entry.model, entry.provider))
            .unwrap_or_default(),
        current.unwrap_or_default()
    )
}

/** The full knowledge of one flow as text
 * Input
    - runtime: &std::path::Path - runtime directory (watchers, incidents)
    - book: &FlowBook - flow knowledge
    - governance: &Governance - zones and flows
    - id: &str - flow id
    - model: Option<&str> - the asking agent's model
 * Output
    - String
*/
pub(crate) fn text(
    runtime: &std::path::Path,
    book: &FlowBook,
    governance: &Governance,
    id: &str,
    model: Option<&str>,
) -> String {
    // The text agents receive about a Flow, line by line: what governance declares, then the
    // knowledge recorded for it (routing, trace, people, context items, tests) and who is watching
    // it
    let mut lines = Vec::new();
    let declared = governance.flows.iter().find(|flow| flow.id == id);
    if let Some(flow) = declared {
        lines.push(format!(
            "Flow {id}: {} (criticality {}, autonomy ceiling {}, {})",
            if flow.description.is_empty() {
                "no description"
            } else {
                &flow.description
            },
            serde_json::to_value(flow.criticality)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_default(),
            flow.autonomy_ceiling.name(),
            serde_json::to_value(flow.status)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_default(),
        ));
        lines.push(format!("Starts at: {}", flow.entry_points.join(", ")));
    }
    // Without recorded knowledge, say so plainly rather than give an empty section
    let Some(knowledge) = book.flows.get(id) else {
        lines.push(
            "No knowledge recorded for this flow yet (no trace, context, people, or tests).".into(),
        );
        return lines.join("\n");
    };
    if let Some(priority) = knowledge.priority {
        lines.push(routing_line(book, priority, model));
    }
    if let Some(trace) = &knowledge.trace {
        lines.push(format!(
            "Approved trace (revision {}, {}): {} functions, {} calls in {} files: {}",
            trace.revision,
            trace.status,
            trace.nodes,
            trace.edges,
            trace.files.len(),
            trace
                .files
                .iter()
                .take(12)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !knowledge.people.is_empty() {
        lines.push(format!(
            "People: {}",
            knowledge
                .people
                .iter()
                .map(|person| format!(
                    "{} ({}{}{})",
                    person.name,
                    serde_json::to_value(person.role)
                        .ok()
                        .and_then(|value| value.as_str().map(str::to_string))
                        .unwrap_or_default(),
                    person
                        .jira
                        .as_ref()
                        .map(|jira| format!(", Jira {jira}"))
                        .unwrap_or_default(),
                    person
                        .slack
                        .as_ref()
                        .map(|slack| format!(", Slack {slack}"))
                        .unwrap_or_default()
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    for item in knowledge.context.iter().filter(|item| item.required) {
        lines.push(format!(
            "Required reading [{}] {} — {}\n{}",
            item.kind.name(),
            item.title,
            item.file.as_deref().unwrap_or(""),
            match &item.excerpt {
                Some(text) => format!("{}\n{}", item.value, text),
                None => item.value.clone(),
            }
        ));
    }
    for item in knowledge.context.iter().filter(|item| !item.required) {
        lines.push(format!(
            "Context [{}] {}: {}{}{}{}",
            item.kind.name(),
            item.title,
            cut(&item.value, ITEM_SHOWN),
            item.unit
                .as_ref()
                .map(|unit| format!(" {unit}"))
                .unwrap_or_default(),
            item.threshold
                .map(|threshold| format!(" (keep within {threshold})"))
                .unwrap_or_default(),
            item.file
                .as_ref()
                .map(|file| format!(
                    " — {file}{}",
                    item.lines
                        .as_ref()
                        .map(|lines| format!(":{lines}"))
                        .unwrap_or_default()
                ))
                .unwrap_or_default()
        ));
    }
    // Tests, with the required ones marked
    let required = knowledge
        .tests
        .iter()
        .filter(|test| test.required)
        .collect::<Vec<_>>();
    if !knowledge.tests.is_empty() {
        lines.push(format!(
            "Tests: {} approved, {} required for every release: {}",
            knowledge.tests.len(),
            required.len(),
            knowledge
                .tests
                .iter()
                .map(|test| format!(
                    "{}{} ({})",
                    test.path,
                    if test.required { " [required]" } else { "" },
                    test.name
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    // Active watchers on the Flow
    let watchers = super::watch::watchers(runtime)
        .into_iter()
        .filter(|watcher| watcher.active && watcher.flow == id)
        .collect::<Vec<_>>();
    lines.push(format!(
        "Watchers: {} active of {} allowed",
        watchers.len(),
        book.watcher_limit(id)
    ));
    let open = super::watch::incidents(runtime)
        .into_iter()
        .filter(|incident| incident.flow == id)
        .take(3)
        .map(|incident| {
            format!(
                "{} {}: {}",
                incident.incident_id, incident.code, incident.summary
            )
        })
        .collect::<Vec<_>>();
    if !open.is_empty() {
        lines.push(format!("Recent incidents: {}", open.join("; ")));
    }
    lines
        .push("This is guidance; it never authorizes anything. Crane decides every action.".into());
    lines.join("\n")
}

/** The short knowledge of the flows a tool call touches, sent with the call
 * Input
    - book: &FlowBook - flow knowledge
    - flows: &BTreeSet<String> - touched flow ids
    - model: Option<&str> - the agent's model
 * Output
    - Option<String> (None when none of them has knowledge)
*/
pub(crate) fn guidance(
    book: &FlowBook,
    flows: &BTreeSet<String>,
    model: Option<&str>,
) -> Option<String> {
    let mut parts = Vec::new();
    for id in flows {
        let Some(knowledge) = book.flows.get(id) else {
            continue;
        };
        let mut lines = vec![format!("Flow knowledge · {id}")];
        if let Some(priority) = knowledge.priority {
            lines.push(routing_line(book, priority, model));
        }
        if !knowledge.people.is_empty() {
            lines.push(format!(
                "Designated: {}",
                knowledge
                    .people
                    .iter()
                    .map(|person| person.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if knowledge.context.iter().any(|item| item.required) {
            lines.push(format!(
                "Required reading before changes: crane-request flow {id}"
            ));
        }
        for item in knowledge
            .context
            .iter()
            .filter(|item| !item.required)
            .take(8)
        {
            lines.push(format!(
                "[{}] {}: {}",
                item.kind.name(),
                item.title,
                cut(&item.value, 200)
            ));
        }
        let required = knowledge
            .tests
            .iter()
            .filter(|test| test.required)
            .map(|test| test.path.clone())
            .collect::<Vec<_>>();
        if !required.is_empty() {
            lines.push(format!(
                "Required tests (every release): {}",
                required.join(", ")
            ));
        }
        if lines.len() > 1 {
            parts.push(lines.join("\n"));
        }
    }
    (!parts.is_empty()).then(|| {
        format!(
            "{}\nAsk for more with 'crane-request flow ID' (guidance only, never authorization).",
            parts.join("\n")
        )
    })
}

/** The flows among touched entities whose model routing a call breaks: enforce_model is on and
 * the agent's model is not of the routed tags (an unknown or untagged model counts as outside)
 * Input
    - book: &FlowBook - flow knowledge
    - flows: &BTreeSet<String> - touched flow ids
    - model: Option<&str> - the agent's model (None: not reported)
 * Output
    - Vec<String> reasons, one per flow
*/
pub(crate) fn model_findings(
    book: &FlowBook,
    flows: &BTreeSet<String>,
    model: Option<&str>,
) -> Vec<String> {
    let mut reasons = Vec::new();
    for id in flows {
        let Some(knowledge) = book
            .flows
            .get(id)
            .filter(|knowledge| knowledge.enforce_model)
        else {
            continue;
        };
        let Some(priority) = knowledge.priority else {
            continue;
        };
        let (tags, _) = route(book, priority, None);
        let tag = model.and_then(|model| tag_of(book, model));
        if !tag.is_some_and(|tag| tags.contains(&tag)) {
            reasons.push(format!(
                "flow {id} is {} and takes models tagged {}; {} — a person must approve this change",
                priority.name(),
                tags.iter().map(|tag| tag.name()).collect::<Vec<_>>().join(", "),
                match (model, tag) {
                    (None, _) => "the agent reported no model".to_string(),
                    (Some(model), None) => format!("{model} has no tag in the organization's model list"),
                    (Some(model), Some(tag)) => format!("{model} is tagged {}", tag.name()),
                }
            ));
        }
    }
    reasons
}
