// Semantic anchors: an engineer selects a code entity once, says in plain language what someone
// changing it should know, and agents get exactly that knowledge while they work. The meaning is
// reviewed and signed; the code it is about is bound by identity (symbol, signature, fingerprint),
// not by line numbers, so it survives verified moves and goes visibly stale when behavior changes.
// Source files stay clean: nothing is written into them (a protect or target an anchor asks for
// uses the existing selections and their markers, approved separately).
//
//   extract  - language adapters (TypeScript/JavaScript, SQL, lexical) producing entities and facts
//   index    - the worktree index, extraction cached by exact content; unsaved-buffer overlays
//   model    - the signed store (.crane/anchors.json), versions, attestations, drafts
//   draft    - choosing an entity (cursor, range, symbol, breadcrumb) and drafting an anchor
//   resolve  - binding and review state now (RESOLVED/RELOCATED/AMBIGUOUS/UNRESOLVED, CURRENT/STALE)
//   context  - the one read-only resolver for the CLI, hooks, agents, and the editor
//   store    - signed changes: approve, approve a policy, reject, request changes, retire
//
// Repositories without .crane/anchors.json behave exactly as before.

pub(crate) mod context;
pub(crate) mod draft;
pub(crate) mod extract;
pub(crate) mod index;
pub(crate) mod model;
pub(crate) mod report;
pub(crate) mod resolve;
pub(crate) mod store;

#[cfg(test)]
mod tests;

use model::{Intent, Mode};

/** Render an anchor in the AgentScript authoring style, for the rule preview (fingerprints stay
 * in the generated metadata, so a person never copies a hash to write a note)
 * Input
    - title: &str - anchor title
    - kind: &str - entity kind
    - qualified: &str - qualified symbol
    - intent: &Intent - authored intent
 * Output
    - String
*/
pub(crate) fn agentscript(title: &str, kind: &str, qualified: &str, intent: &Intent) -> String {
    let name = title
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut characters = word.chars();
            characters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(characters).collect()
            })
        })
        .collect::<String>();
    let name = if name.is_empty()
        || name
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_digit())
    {
        format!("Anchor{name}")
    } else {
        name
    };
    let quote = |text: &str| serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    let mut lines = vec![format!("anchor {name} on {kind} {} {{", quote(qualified))];
    lines.push(format!("  meaning {}", quote(&intent.meaning)));
    if let Some(owner) = &intent.owner {
        lines.push(format!("  owner {}", quote(owner)));
    }
    if let Some(flow) = &intent.flow {
        lines.push(format!("  flow {flow}"));
    }
    if let Some(zone) = &intent.zone {
        lines.push(format!("  zone {zone}"));
    }
    for test in &intent.tests {
        lines.push(format!("  test {}", quote(test)));
    }
    if intent.mode != Mode::Guidance {
        lines.push(format!(
            "  {}{}",
            intent.mode.name(),
            intent
                .change_type
                .as_deref()
                .map(|kind| format!(" change_type {kind}"))
                .unwrap_or_default()
        ));
    }
    lines.push("}".into());
    lines.join("\n")
}

/** Answer an agent's 'crane-request anchor …' through its hook. Agents can look anchors up and
 * suggest a meaning (a draft or a suggestion on one); they can never approve, sign, or change
 * policy, and nothing they write becomes a rule
 * Input
    - workspace: &crate::governance::workspace::Workspace - repository
    - session: &str - the asking session
    - mode: &str - its autonomy mode
    - rest: &[String] - words after 'anchor'
 * Output
    - Result<String, String> the answer, or why it is refused
*/
pub(crate) fn agent_request(
    workspace: &crate::governance::workspace::Workspace,
    session: &str,
    mode: &str,
    rest: &[String],
) -> Result<String, String> {
    let words = rest.iter().map(String::as_str).collect::<Vec<_>>();
    match words.as_slice() {
        ["suggest", target, "--meaning", meaning] => {
            crate::flow::agent::no_secret("the suggested meaning", meaning)?;
            let (boundary, book, drafts, index) = context::open(workspace, None, 3000)?;
            let _ = boundary;
            let by = format!("agent:{session}");
            let suggestion = model::Suggestion { text: (*meaning).to_string(), by: by.clone(), at: crate::platform::now_millis() };
            // A suggestion on an existing anchor or draft is attached to a draft; nothing changes
            // what the anchor says until a person reviews it
            let (id, crumbs) = if model::is_anchor_id(target) {
                let version = book.anchors.get(*target).and_then(model::Anchor::current);
                let draft = drafts.iter().find(|draft| draft.anchor_id == *target);
                let symbol = version
                    .map(|version| format!("{}:{}", version.binding.locator.path, version.binding.qualified))
                    .or_else(|| draft.map(|draft| format!("{}:{}", draft.binding.locator.path, draft.binding.qualified)))
                    .ok_or_else(|| format!("there is no anchor {target}"))?;
                ((*target).to_string(), draft::locate(&index, &draft::At::Symbol(symbol))?)
            } else {
                let crumbs = draft::locate(&index, &draft::At::parse(target))?;
                let existing = drafts.iter().find(|draft| draft.binding.qualified == crumbs[0].qualified && draft.binding.module == crumbs[0].module).map(|draft| draft.anchor_id.clone());
                (existing.unwrap_or_else(|| draft::next_id(workspace, &book)), crumbs)
            };
            let entity = crumbs[0];
            let previous = draft::load(workspace, &id)?;
            let base = book.anchors.get(&id).and_then(model::Anchor::current);
            let intent = previous.as_ref().map(|draft| draft.intent.clone()).or_else(|| base.map(|version| version.intent.clone())).unwrap_or_else(|| Intent {
                title: draft::inferred_title(entity),
                meaning: String::new(),
                ..Intent::default()
            });
            let made = draft::build(
                draft::NewDraft {
                    anchor_id: id.clone(),
                    purpose: if base.is_some() { model::Purpose::Update } else { model::Purpose::Create },
                    base,
                    proposed_by: previous.as_ref().map_or(by, |draft| draft.proposed_by.clone()),
                    binding: draft::binding(&workspace.repository_id, entity, &index),
                    entity,
                    intent,
                    carry: previous.as_ref().map_or_else(model::Carry::defaults, |draft| draft.carry.clone()),
                    suggestion: Some(suggestion),
                    preview: false,
                },
                previous,
                crate::platform::now_millis(),
            );
            draft::save(workspace, &made)?;
            Ok(format!("Recorded your suggestion on {id} ({}) as unreviewed. A person reviews it; it guides no one until then and never grants anything.", entity.qualified))
        }
        ["suggest", ..] => Err("usage: crane-request anchor suggest ID|PATH:LINE|SYMBOL --meaning TEXT".into()),
        [target] => {
            let (boundary, book, drafts, index) = context::open(workspace, None, 3000)?;
            let ask = if model::is_anchor_id(target) { context::Ask::Anchor((*target).to_string()) } else { context::Ask::At(draft::At::parse(target)) };
            let viewer = context::Viewer { agent: true, session: Some(session.into()), task: std::env::var("CRANE_TASK_ID").ok(), agent_name: None, mode: mode.into() };
            let answer = context::answer(&boundary, &book, &drafts, &index, &ask, &viewer, context::configured_budget())?;
            Ok(answer.text)
        }
        _ => Err("usage: crane-request anchor ID|PATH:LINE|SYMBOL, or crane-request anchor suggest ID|PATH:LINE|SYMBOL --meaning TEXT".into()),
    }
}
