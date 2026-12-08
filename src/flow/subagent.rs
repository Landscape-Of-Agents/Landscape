// Subagents: the configured form of a watcher (flow/watch.rs). A subagent has no type: what it does
// is the list of actions a person gives it, from one catalog.
//
// A subagent works on any flows and zones of the repository (its targets): one flow, several
// flows, a zone shared by flows, or a mix. A flow may have several subagents, and a subagent may
// travel from one flow to another ('crane flow subagent travel', or a configuration that changes
// its targets). Each flow and each zone holds at most 3 subagents (pending or active), and at most
// one of them created by an agent; a subagent takes a place on every target it has. A zone target
// covers the flows that run through the zone: their checks, incidents, and context are its own.
//
// A subagent is constrained by all its targets: its autonomy ceiling is at most the lowest
// ceiling among them, and every action it may take needs no more than that. A configuration that
// asks for more fails with an error that says what to raise first (the ceilings in
// .crane/governance.yaml). Only a person's manual trigger reaches beyond its targets, for that
// one run, and it is recorded.
//
// Creating a subagent, changing its configuration, and travelling wait for a person's approval
// (in Landscape, or 'crane flow subagent approve'), which checks the bounds and the places again.
// A subagent has standing context and actions of its own but no volatile context: when it runs,
// the common context of the flows it covers is its volatile context. When a flow or zone it works
// on is removed, it leaves that target; with no target left, it is terminated.
//
// Its model comes from the organization's tagged models and moves on a ladder: strong first, one
// tag lighter after quiet days without an incident, back to strong on an incident (flow/ladder.rs).
// A person narrows the models it may use, pins one, or sets the quiet days in its configuration.
// Crane still calls no model: the model is handed to the agent that works for the subagent.
//
// Actions call the services this machine has connected (flow/actions.rs): Slack messages, the Jira
// ticket, Datadog monitors and Grafana alerts, a Google Meet, an on-call page (PagerDuty, Opsgenie,
// or a webhook), and the pull request of the designated branch on GitHub (opened, then reviewed
// against the traced files of its flows). RCA notes and flow context are proposals a person
// approves; a code change is asked of the parent agent session (a subagent has no model to write
// code). Each action reports exactly what the service answered, or that it is not connected.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::model::FlowBook;
use super::watch::{self, Incident, Proposal, Watcher};
use crate::governance::workspace::Workspace;
use crate::governance::zones::{Ceiling, Governance};

/** Most subagents one flow or one zone holds, pending or active */
pub(crate) const MAX_PER_FLOW: u32 = 3;

/** Most subagents of one flow or zone an agent may have created, pending or active */
pub(crate) const MAX_AGENT_PER_FLOW: u32 = 1;

/** Most targets one subagent has */
pub(crate) const MAX_TARGETS: usize = 16;

/** Actions of the subtypes that were removed; a configuration written with them reads without them
 * (an incident now runs every subagent of its flow, so nothing activates the others) */
const LEGACY_ACTIONS: &[&str] = &["activate_incident"];

/** Most manual runs kept per subagent */
const MAX_RUNS: usize = 20;

/** Largest configuration a subagent takes (bytes of JSON) */
const MAX_CONFIG_BYTES: usize = 16 * 1024;

/** Lifecycle states */
pub(crate) const PENDING: &str = "PENDING_APPROVAL";
pub(crate) const ACTIVE: &str = "ACTIVE";
pub(crate) const STOPPED: &str = "STOPPED";
pub(crate) const TERMINATED: &str = "TERMINATED";

/** An action a subagent may take
 * Fields
    - id: &'static str - name used in configurations
    - label: &'static str - what it does
    - integration: Option<&'static str> - the integration it needs
    - ceiling: Ceiling - the least autonomy it needs
    - runs: &'static str - "crane" (Crane does it), "integration" (calls the service when Crane
      can; it reports what the service answered)
*/
pub(crate) struct ActionSpec {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) integration: Option<&'static str>,
    pub(crate) ceiling: Ceiling,
    pub(crate) runs: &'static str,
}

/** Every action a subagent may be given (one catalog: subagents have no type) */
pub(crate) static ACTIONS: &[ActionSpec] = &[
    ActionSpec {
        id: "watch_checks",
        label: "Run the checks of its flows (trace drift, required tests, denials) without a model",
        integration: None,
        ceiling: Ceiling::Observe,
        runs: "crane",
    },
    ActionSpec {
        id: "check_metrics",
        label: "Read observability metrics and monitors (Datadog, Grafana)",
        integration: Some("datadog|grafana"),
        ceiling: Ceiling::Observe,
        runs: "integration",
    },
    ActionSpec {
        id: "read_jira_ticket",
        label: "Read the Jira ticket of the task",
        integration: Some("jira"),
        ceiling: Ceiling::Observe,
        runs: "integration",
    },
    ActionSpec {
        id: "notify_parent",
        label: "Tell the parent agent session (with its next tool call), with the model to use",
        integration: None,
        ceiling: Ceiling::Observe,
        runs: "crane",
    },
    ActionSpec {
        id: "notify_people",
        label: "Message the people of its flows on Slack",
        integration: Some("slack"),
        ceiling: Ceiling::Observe,
        runs: "integration",
    },
    ActionSpec {
        id: "create_meeting",
        label: "Open a Google Meet for the incident",
        integration: Some("google_meet"),
        ceiling: Ceiling::Assisted,
        runs: "integration",
    },
    ActionSpec {
        id: "page_oncall",
        label: "Trigger the on-call status (page the rotation)",
        integration: Some("oncall"),
        ceiling: Ceiling::Assisted,
        runs: "integration",
    },
    ActionSpec {
        id: "write_rca",
        label: "Write RCA notes as flow context (a proposal a person approves)",
        integration: None,
        ceiling: Ceiling::Assisted,
        runs: "crane",
    },
    ActionSpec {
        id: "update_flow_context",
        label: "Update a flow's context (a proposal a person approves)",
        integration: None,
        ceiling: Ceiling::Assisted,
        runs: "crane",
    },
    ActionSpec {
        id: "review_edits",
        label: "Review edits made during the incident",
        integration: Some("github"),
        ceiling: Ceiling::Assisted,
        runs: "integration",
    },
    ActionSpec {
        id: "open_pull_request",
        label: "Open a pull request on the designated branch",
        integration: Some("github"),
        ceiling: Ceiling::Delegated,
        runs: "integration",
    },
    ActionSpec {
        id: "propose_code_change",
        label: "Ask the parent agent session for a code change on the designated branch, with the model to use",
        integration: None,
        ceiling: Ceiling::Delegated,
        runs: "crane",
    },
];

/** What a subagent is set up to do
 * Fields
    - actions: Vec<String> - actions it may take (from ACTIONS)
    - context: Vec<String> - standing context of its own (not volatile; the common context of the
      flows it covers is its volatile context)
    - parameters: Map<String, Value> - values its actions use (jira_issue, metrics, branch base, ...)
    - integrations: Vec<String> - the integrations it uses
    - branch: Option<String> - the designated branch (pull requests and code changes)
    - ceiling: String - its autonomy ceiling (at most the lowest of its targets)
    - targets: Vec<String> - the flows and zones it works on ("flow:ID", "zone:ID")
    - models: Vec<String> - the models it may use (empty: every available tagged model)
    - pinned_model: Option<String> - a model a person pinned (the ladder still moves)
    - quiet_days: Option<u32> - days without an incident before it steps down one tag (default 7)
*/
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SubagentConfig {
    pub(crate) actions: Vec<String>,
    pub(crate) context: Vec<String>,
    pub(crate) parameters: Map<String, Value>,
    pub(crate) integrations: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) branch: Option<String>,
    pub(crate) ceiling: String,
    pub(crate) targets: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) models: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pinned_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) quiet_days: Option<u32>,
}

/** A change waiting for a person's approval
 * Fields
    - kind: String - create, configure, or travel
    - purpose: Option<String> - the new purpose
    - checks: Option<Vec<String>> - the new checks
    - config: SubagentConfig - the configuration it would have
    - requested_by: String - a person's name, or agent:SESSION
    - requested_at: u64 - Unix milliseconds
*/
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PendingChange {
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) checks: Option<Vec<String>>,
    pub(crate) config: SubagentConfig,
    pub(crate) requested_by: String,
    pub(crate) requested_at: u64,
}

/** One run of a subagent's actions: triggered by a person (a manual trigger, which may reach beyond
 * its targets for this run), or by an incident on one of its flows
 * Fields
    - run_id: String - identifier ("run_…")
    - by: String - the person, or incident:ID
    - at: u64 - Unix milliseconds
    - reason: String - why
    - beyond: Vec<String> - targets outside its own reached in this run only
    - outcomes: Vec<Value> - one {action, result, detail} per action
    - model: Option<String> - the model it handed over in this run
*/
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Run {
    pub(crate) run_id: String,
    pub(crate) by: String,
    pub(crate) at: u64,
    pub(crate) reason: String,
    #[serde(default)]
    pub(crate) beyond: Vec<String>,
    pub(crate) outcomes: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
}

/** A subagent's state: PENDING_APPROVAL, ACTIVE, STOPPED, or TERMINATED (a watcher written before
 * subagents had states reads as ACTIVE or STOPPED)
 * Input
    - watcher: &Watcher - subagent
 * Output
    - &str
*/
pub(crate) fn status(watcher: &Watcher) -> &str {
    match watcher.status.as_str() {
        "" if watcher.active => ACTIVE,
        "" => STOPPED,
        other => other,
    }
}

/** Report whether a subagent takes places on its targets (pending or active)
 * Input
    - watcher: &Watcher - subagent
 * Output
    - bool
*/
pub(crate) fn holds_place(watcher: &Watcher) -> bool {
    matches!(status(watcher), PENDING | ACTIVE)
}

/** The targets a subagent works on now: its configuration's, or its flow for one written before
 * targets
 * Input
    - watcher: &Watcher - subagent
 * Output
    - Vec<String>
*/
pub(crate) fn targets_of(watcher: &Watcher) -> Vec<String> {
    if watcher.config.targets.is_empty() && !watcher.flow.is_empty() {
        vec![format!("flow:{}", watcher.flow)]
    } else {
        watcher.config.targets.clone()
    }
}

/** Every target a subagent takes a place on: its targets now, and those of a pending change
 * Input
    - watcher: &Watcher - subagent
 * Output
    - BTreeSet<String>
*/
fn places_of(watcher: &Watcher) -> BTreeSet<String> {
    let mut places = targets_of(watcher).into_iter().collect::<BTreeSet<_>>();
    if let Some(pending) = &watcher.pending {
        places.extend(pending.config.targets.iter().cloned());
    }
    places
}

/** Read a subagent written before targets and types went away as its new form: its flow becomes
 * its target, and actions of the removed types are dropped (nothing else changes)
 * Input
    - watcher: &mut Watcher - subagent as read
 * Output
    - None
*/
pub(crate) fn upgrade(watcher: &mut Watcher) {
    let legacy = |config: &mut SubagentConfig| {
        config
            .actions
            .retain(|action| !LEGACY_ACTIONS.contains(&action.as_str()));
    };
    if watcher.config.targets.is_empty()
        && !watcher.flow.is_empty()
        && !watcher.config.actions.is_empty()
    {
        watcher.config.targets = vec![format!("flow:{}", watcher.flow)];
    }
    legacy(&mut watcher.config);
    if let Some(pending) = watcher.pending.as_mut() {
        if pending.config.targets.is_empty() && !watcher.flow.is_empty() {
            pending.config.targets = vec![format!("flow:{}", watcher.flow)];
        }
        legacy(&mut pending.config);
    }
    if watcher.flows.is_empty() && !watcher.flow.is_empty() {
        watcher.flows = vec![watcher.flow.clone()];
    }
}

/** The flows a list of targets covers: each flow target, and every flow that runs through a zone
 * target (targets no longer declared cover nothing)
 * Input
    - targets: &[String] - "flow:ID", "zone:ID"
    - governance: &Governance - .crane/governance.yaml
 * Output
    - BTreeSet<String> - flow ids
*/
pub(crate) fn covered_flows(targets: &[String], governance: &Governance) -> BTreeSet<String> {
    let mut flows = BTreeSet::new();
    for target in targets {
        if let Some(flow) = target.strip_prefix("flow:") {
            if governance.flows.iter().any(|declared| declared.id == flow) {
                flows.insert(flow.to_string());
            }
        } else if let Some(zone) = target.strip_prefix("zone:") {
            flows.extend(
                governance
                    .flows
                    .iter()
                    .filter(|declared| declared.stages.iter().any(|stage| stage.id == zone))
                    .map(|declared| declared.id.clone()),
            );
        }
    }
    flows
}

/** Read a ceiling name
 * Input
    - text: &str - observe, assisted, delegated, or autonomous
 * Output
    - Result<Ceiling, String>
*/
fn ceiling_of(text: &str) -> Result<Ceiling, String> {
    serde_json::from_value(json!(text.trim().to_ascii_lowercase()))
        .map_err(|_| format!("ceiling '{text}' is one of observe, assisted, delegated, autonomous"))
}

/** Where a set of targets stands: the lowest ceiling among them, and every target declared now
 * Fields
    - ceiling: Ceiling - the lowest autonomy ceiling of the targets
    - declared: BTreeSet<String> - every "flow:ID" and "zone:ID" of .crane/governance.yaml
*/
#[derive(Debug, Clone)]
pub(crate) struct Bounds {
    pub(crate) ceiling: Ceiling,
    pub(crate) declared: BTreeSet<String>,
}

/** Every target a subagent may have: each declared flow and zone
 * Input
    - governance: &Governance - .crane/governance.yaml
 * Output
    - BTreeSet<String> - "flow:ID" and "zone:ID"
*/
pub(crate) fn declared_targets(governance: &Governance) -> BTreeSet<String> {
    let mut declared = BTreeSet::new();
    declared.extend(
        governance
            .flows
            .iter()
            .map(|flow| format!("flow:{}", flow.id)),
    );
    declared.extend(
        governance
            .zones
            .iter()
            .map(|zone| format!("zone:{}", zone.id)),
    );
    declared
}

/** The bounds of a set of targets in a governance file
 * Input
    - governance: &Governance - .crane/governance.yaml
    - targets: &[String] - "flow:ID", "zone:ID"
 * Output
    - Result<Bounds, String>
    - Error naming each target that is not declared, or when there is none
*/
pub(crate) fn bounds_in(governance: &Governance, targets: &[String]) -> Result<Bounds, String> {
    let declared = declared_targets(governance);
    let unknown = targets
        .iter()
        .filter(|target| !declared.contains(*target))
        .cloned()
        .collect::<Vec<_>>();
    if !unknown.is_empty() {
        return Err(format!(
            "{} {} not a flow or zone of .crane/governance.yaml (give flow:ID or zone:ID)",
            unknown.join(", "),
            if unknown.len() == 1 { "is" } else { "are" }
        ));
    }
    if targets.is_empty() {
        return Err("give it at least one flow or zone to work on".into());
    }
    let ceiling = targets
        .iter()
        .filter_map(|target| {
            if let Some(flow) = target.strip_prefix("flow:") {
                governance
                    .flows
                    .iter()
                    .find(|declared| declared.id == flow)
                    .map(|declared| declared.autonomy_ceiling)
            } else {
                let zone = target.strip_prefix("zone:")?;
                governance
                    .zones
                    .iter()
                    .find(|declared| declared.id == zone)
                    .map(|declared| declared.autonomy_ceiling)
            }
        })
        .min()
        .unwrap_or(Ceiling::Observe);
    Ok(Bounds { ceiling, declared })
}

/** The bounds of a set of targets, from .crane/governance.yaml
 * Input
    - workspace: &Workspace - repository
    - targets: &[String] - "flow:ID", "zone:ID"
 * Output
    - Result<Bounds, String>
*/
pub(crate) fn bounds_of(workspace: &Workspace, targets: &[String]) -> Result<Bounds, String> {
    bounds_in(&crate::governance::zones::load(workspace)?, targets)
}

/** Read a target as given by a person or an agent: flow:ID or zone:ID, or a bare id that is a flow
 * Input
    - text: &str - the target
 * Output
    - String
*/
pub(crate) fn target_of(text: &str) -> String {
    let text = text.trim();
    if text.starts_with("flow:") || text.starts_with("zone:") {
        text.to_string()
    } else {
        format!("flow:{text}")
    }
}

/** The configuration a new subagent starts with: every read-only (Observe) action, its targets, and
 * the lowest ceiling among them. A person gives it more with --config
 * Input
    - targets: &[String] - its flows and zones
    - bounds: &Bounds - their bounds
 * Output
    - SubagentConfig
*/
pub(crate) fn default_config(targets: &[String], bounds: &Bounds) -> SubagentConfig {
    let chosen = ACTIONS
        .iter()
        .filter(|action| action.ceiling == Ceiling::Observe && action.ceiling <= bounds.ceiling)
        .collect::<Vec<_>>();
    let mut integrations = chosen
        .iter()
        .filter_map(|action| action.integration)
        .flat_map(|names| names.split('|'))
        .map(str::to_string)
        .collect::<Vec<_>>();
    integrations.sort();
    integrations.dedup();
    SubagentConfig {
        actions: chosen.iter().map(|action| action.id.to_string()).collect(),
        integrations,
        ceiling: bounds.ceiling.name().to_string(),
        targets: targets.to_vec(),
        ..SubagentConfig::default()
    }
}

/** Check a configuration against the bounds of its targets and the organization's models: every
 * way it asks for more than they allow, so a person sees all of them at once
 * Input
    - config: &SubagentConfig - configuration
    - checks: &[String] - the Crane-run checks it has
    - bounds: &Bounds - the bounds of its targets
    - book: &FlowBook - the organization's models
 * Output
    - Result<(), String> - the problems, one per line, ending with how to resolve them
*/
pub(crate) fn check(
    config: &SubagentConfig,
    checks: &[String],
    bounds: &Bounds,
    book: &FlowBook,
) -> Result<(), String> {
    // Collect every problem so the person can fix them together; a configuration may only narrow
    // what the bounds of its targets allow
    let mut problems = Vec::new();
    let ceiling = match ceiling_of(&config.ceiling) {
        Ok(ceiling) => Some(ceiling),
        Err(error) => {
            problems.push(error);
            None
        }
    };
    // Its ceiling may not exceed the lowest ceiling of its targets
    if let Some(ceiling) = ceiling {
        if ceiling > bounds.ceiling {
            problems.push(format!(
                "its ceiling {} is above {}, the lowest ceiling of its flows and zones",
                ceiling.name(),
                bounds.ceiling.name()
            ));
        }
    }
    // Each action must be in the catalog and fit under the allowed ceiling; the integrations an
    // action names are the only ones that may be configured
    let allowed = ceiling.unwrap_or(bounds.ceiling).min(bounds.ceiling);
    let mut wanted = BTreeSet::new();
    for id in &config.actions {
        match ACTIONS.iter().find(|action| action.id == id) {
            None => problems.push(format!(
                "action '{id}' is not a subagent action ({})",
                ACTIONS
                    .iter()
                    .map(|action| action.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Some(action) if action.ceiling > allowed => problems.push(format!(
                "action '{id}' needs the {} ceiling, more than the {} it may have",
                action.ceiling.name(),
                allowed.name()
            )),
            Some(action) => {
                if let Some(names) = action.integration {
                    wanted.extend(names.split('|'));
                }
            }
        }
    }
    if config.actions.is_empty() {
        problems.push("give it at least one action".into());
    }
    for name in &config.integrations {
        if !wanted.contains(name.as_str()) {
            problems.push(format!(
                "integration '{name}' is not used by any of its actions"
            ));
        }
    }
    // Targets: declared flows or zones, at least one, at most MAX_TARGETS, each once
    for target in &config.targets {
        if !bounds.declared.contains(target) {
            problems.push(format!(
                "target '{target}' is not a flow or zone of .crane/governance.yaml"
            ));
        }
    }
    if config.targets.is_empty() {
        problems.push("give it at least one flow or zone to work on".into());
    }
    if config.targets.len() > MAX_TARGETS {
        problems.push(format!(
            "it may work on at most {MAX_TARGETS} flows and zones"
        ));
    }
    if config.targets.iter().collect::<BTreeSet<_>>().len() != config.targets.len() {
        problems.push("each flow or zone is given once".into());
    }
    // A designated branch must be a valid name
    if let Some(branch) = &config.branch {
        if branch.is_empty()
            || branch.starts_with('-')
            || branch.contains("..")
            || branch
                .chars()
                .any(|character| character.is_whitespace() || "~^:?*[\\".contains(character))
        {
            problems.push(format!("branch '{branch}' is not a valid branch name"));
        }
    }
    if checks.is_empty() && config.actions.iter().any(|id| id == "watch_checks") {
        problems.push("a subagent that runs its flows' checks needs at least one check".into());
    }
    // Models: listed by the organization; the pinned one must be usable (tagged, and allowed)
    let listed = |model: &str| {
        book.models
            .iter()
            .find(|entry| entry.model.eq_ignore_ascii_case(model))
    };
    for model in &config.models {
        if listed(model).is_none() {
            problems.push(format!(
                "model '{model}' is not in the organization's list ('crane flow models add')"
            ));
        }
    }
    if let Some(pinned) = &config.pinned_model {
        match listed(pinned) {
            None => problems.push(format!(
                "the pinned model '{pinned}' is not in the organization's list"
            )),
            Some(entry) if entry.tag.is_none() => problems.push(format!(
                "the pinned model '{pinned}' has no tag; tag it first ('crane flow models tag')"
            )),
            Some(_)
                if !config.models.is_empty()
                    && !config
                        .models
                        .iter()
                        .any(|model| model.eq_ignore_ascii_case(pinned)) =>
            {
                problems.push(format!(
                    "the pinned model '{pinned}' is not one of the models it may use"
                ))
            }
            Some(_) => {}
        }
    }
    if let Some(days) = config.quiet_days {
        if !(1..=super::ladder::MAX_QUIET_DAYS).contains(&days) {
            problems.push(format!(
                "quiet_days is from 1 to {}",
                super::ladder::MAX_QUIET_DAYS
            ));
        }
    }
    for item in &config.context {
        if crate::telemetry::redact::redact(item).1 > 0 {
            problems.push("a context item looks like it holds a secret".into());
        }
    }
    // An address must be a full https URL (whether it answers is checked before it is kept)
    for url in crate::platform::probe::urls_in(&Value::Object(config.parameters.clone())) {
        if let Err(error) = crate::platform::probe::syntax(&url) {
            problems.push(format!("parameter address: {error}"));
        }
    }
    let size = serde_json::to_vec(config)
        .map(|bytes| bytes.len())
        .unwrap_or(0);
    if size > MAX_CONFIG_BYTES {
        problems.push(format!(
            "the configuration is {size} bytes, above {MAX_CONFIG_BYTES}"
        ));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the subagent asks for more than its flows and zones allow:\n- {}\nA subagent stays within its targets. To give it more, raise their autonomy ceilings in .crane/governance.yaml (or list the model) first, then configure the subagent again.",
            problems.join("\n- ")
        ))
    }
}

/** Merge a JSON patch into a configuration: a field given replaces it, null resets it, and fields
 * not given stay (parameters merge key by key)
 * Input
    - base: &SubagentConfig - current configuration
    - patch: &Value - a JSON object
 * Output
    - Result<SubagentConfig, String>
*/
pub(crate) fn merge(base: &SubagentConfig, patch: &Value) -> Result<SubagentConfig, String> {
    let patch = patch
        .as_object()
        .ok_or("the configuration must be a JSON object")?;
    let known = [
        "actions",
        "context",
        "parameters",
        "integrations",
        "branch",
        "ceiling",
        "targets",
        "models",
        "pinned_model",
        "quiet_days",
    ];
    if let Some(unknown) = patch.keys().find(|key| !known.contains(&key.as_str())) {
        return Err(format!(
            "unknown configuration field '{unknown}' (use {})",
            known.join(", ")
        ));
    }
    let mut merged = serde_json::to_value(base).map_err(crate::platform::io_error)?;
    let object = merged
        .as_object_mut()
        .ok_or("configuration is not an object")?;
    for (key, value) in patch {
        if key == "parameters" {
            if let (Some(into), Some(from)) = (
                object.get_mut("parameters").and_then(Value::as_object_mut),
                value.as_object(),
            ) {
                for (name, item) in from {
                    if item.is_null() {
                        into.remove(name);
                    } else {
                        into.insert(name.clone(), item.clone());
                    }
                }
                continue;
            }
        }
        if value.is_null() {
            object.remove(key);
        } else {
            object.insert(key.clone(), value.clone());
        }
    }
    serde_json::from_value(merged).map_err(|error| format!("invalid configuration: {error}"))
}

/** Check that each flow and zone a subagent would work on has a place for it: at most
 * MAX_PER_FLOW pending or active subagents on each (and a flow's own lower limit), at most
 * MAX_AGENT_PER_FLOW of them created by an agent
 * Input
    - book: &FlowBook - flow knowledge (a flow's limit)
    - existing: &[Watcher] - subagents of this machine
    - targets: &[String] - the flows and zones it would work on
    - by_agent: bool - an agent created it
    - except: Option<&str> - the subagent itself, when it changes its targets (not counted)
 * Output
    - Result<(), String>
*/
pub(crate) fn has_room(
    book: &FlowBook,
    existing: &[Watcher],
    targets: &[String],
    by_agent: bool,
    except: Option<&str>,
) -> Result<(), String> {
    for target in targets {
        let holding = existing
            .iter()
            .filter(|watcher| {
                holds_place(watcher)
                    && Some(watcher.watcher_id.as_str()) != except
                    && places_of(watcher).contains(target)
            })
            .collect::<Vec<_>>();
        let limit = target.strip_prefix("flow:").map_or(MAX_PER_FLOW, |flow| {
            book.watcher_limit(flow).min(MAX_PER_FLOW)
        });
        if holding.len() as u32 >= limit {
            return Err(format!(
                "{target} already has {} subagent(s) pending or active, its limit of {limit} (a flow or zone has at most {MAX_PER_FLOW}); stop one, or move one elsewhere, first",
                holding.len()
            ));
        }
        if by_agent {
            let by_agents = holding
                .iter()
                .filter(|watcher| watcher.created_by == "agent")
                .count() as u32;
            if by_agents >= MAX_AGENT_PER_FLOW {
                return Err(format!(
                    "{target} already has a subagent created by an agent (at most {MAX_AGENT_PER_FLOW}); a person creates more"
                ));
            }
        }
    }
    Ok(())
}

/** Approve a subagent's pending creation, configuration, or travel: the bounds of its targets, the
 * organization's models, and the places on its targets are checked again (they may have changed),
 * then it becomes active with the new configuration. A new subagent starts its model ladder on
 * strong; a changed one keeps its place on the ladder and picks again among the models it may use
 * Input
    - workspace: &Workspace - repository
    - runtime: &Path - runtime directory
    - id: &str - subagent
    - by: &str - the person approving
 * Output
    - Result<Watcher, String>
*/
pub(crate) fn approve(
    workspace: &Workspace,
    runtime: &Path,
    id: &str,
    by: &str,
) -> Result<Watcher, String> {
    let snapshot = watch::watchers(runtime);
    let current = snapshot
        .iter()
        .find(|watcher| watcher.watcher_id == id)
        .ok_or_else(|| format!("{id} is not a subagent of this machine"))?;
    let change = current
        .pending
        .clone()
        .ok_or_else(|| format!("{id} has nothing waiting for approval"))?;
    let book = FlowBook::of(&crate::governance::state::State::load(workspace)?)?;
    let governance = crate::governance::zones::load(workspace)?;
    let bounds = bounds_in(&governance, &change.config.targets)?;
    let checks = change
        .checks
        .clone()
        .unwrap_or_else(|| current.checks.clone());
    check(&change.config, &checks, &bounds, &book)?;
    has_room(
        &book,
        &snapshot,
        &change.config.targets,
        current.created_by == "agent",
        Some(id),
    )?;
    let flows = covered_flows(&change.config.targets, &governance);
    let incidents = watch::incidents(runtime);
    let now = crate::platform::now_millis();
    let mut approved = None;
    watch::update_watchers(runtime, |all| {
        let watcher = all
            .iter_mut()
            .find(|watcher| watcher.watcher_id == id)
            .ok_or_else(|| format!("{id} is not a subagent of this machine"))?;
        if matches!(status(watcher), STOPPED | TERMINATED) {
            return Err(format!(
                "{id} is {}; it cannot be approved",
                status(watcher)
            ));
        }
        let change = watcher
            .pending
            .take()
            .ok_or_else(|| format!("{id} has nothing waiting for approval"))?;
        if let Some(purpose) = change.purpose {
            watcher.purpose = purpose;
        }
        if let Some(checks) = change.checks {
            watcher.checks = checks;
        }
        watcher.config = change.config;
        watcher.flows = flows.iter().cloned().collect();
        if let Some(home) = flows.iter().next() {
            if !flows.contains(&watcher.flow) {
                watcher.flow = home.clone();
            }
        }
        watcher.status = ACTIVE.into();
        watcher.active = true;
        watcher.approved_by = Some(by.to_string());
        // The ladder starts on strong at creation; a change picks again from where it stands
        let last = if change.kind == "create" {
            watcher.model = super::ladder::ModelState::default();
            None
        } else {
            super::ladder::last_incident(&incidents, &flows)
        };
        let config = watcher.config.clone();
        super::ladder::advance(&mut watcher.model, &book, &config, last, now);
        approved = Some(watcher.clone());
        Ok(())
    })?;
    let watcher = approved.ok_or("the subagent was not approved")?;
    crate::platform::notes::note(
        "FLOW_SUBAGENT_APPROVED",
        json!({"flow": watcher.flow, "flows": watcher.flows, "watcher": id, "kind": change.kind, "model": watcher.model.model, "by": "person"}),
    );
    Ok(watcher)
}

/** Reject a subagent's pending change: a pending creation ends the subagent, a pending
 * configuration or travel is dropped and the subagent keeps the one it had
 * Input
    - runtime: &Path - runtime directory
    - id: &str - subagent
    - by: &str - the person rejecting
 * Output
    - Result<Watcher, String>
*/
pub(crate) fn reject(runtime: &Path, id: &str, by: &str) -> Result<Watcher, String> {
    let mut rejected = None;
    watch::update_watchers(runtime, |all| {
        let watcher = all
            .iter_mut()
            .find(|watcher| watcher.watcher_id == id)
            .ok_or_else(|| format!("{id} is not a subagent of this machine"))?;
        let change = watcher
            .pending
            .take()
            .ok_or_else(|| format!("{id} has nothing waiting for approval"))?;
        if change.kind == "create" {
            watcher.status = STOPPED.into();
            watcher.active = false;
            watcher.stopped_by = Some(by.to_string());
            watcher.ended_at = Some(crate::platform::now_millis());
        }
        rejected = Some(watcher.clone());
        Ok(())
    })?;
    let watcher = rejected.ok_or("nothing was rejected")?;
    crate::platform::notes::note(
        "FLOW_SUBAGENT_APPROVED",
        json!({"flow": watcher.flow, "watcher": id, "kind": "rejected", "by": "person"}),
    );
    Ok(watcher)
}

/** Take the flows and zones that are no longer in .crane/governance.yaml away from every subagent
 * (after one is removed): a subagent keeps working on the rest, and is terminated when none is
 * left. A pending change loses them too
 * Input
    - workspace: &Workspace - repository
    - runtime: &Path - runtime directory
 * Output
    - Result<Vec<(String, String)>, String> - the subagents terminated, with why
*/
pub(crate) fn terminate_orphans(
    workspace: &Workspace,
    runtime: &Path,
) -> Result<Vec<(String, String)>, String> {
    let governance = crate::governance::zones::load(workspace)?;
    let declared = declared_targets(&governance);
    let live = |watcher: &Watcher| !matches!(status(watcher), STOPPED | TERMINATED);
    if !watch::watchers(runtime).iter().any(|watcher| {
        live(watcher)
            && places_of(watcher)
                .iter()
                .any(|target| !declared.contains(target))
    }) {
        return Ok(Vec::new());
    }
    let mut ended = Vec::new();
    watch::update_watchers(runtime, |all| {
        for watcher in all.iter_mut().filter(|watcher| live(watcher)) {
            let targets = targets_of(watcher);
            let gone = targets
                .iter()
                .filter(|target| !declared.contains(*target))
                .cloned()
                .collect::<Vec<_>>();
            if let Some(pending) = watcher.pending.as_mut() {
                pending
                    .config
                    .targets
                    .retain(|target| declared.contains(target));
            }
            if gone.is_empty() {
                continue;
            }
            let kept = targets
                .into_iter()
                .filter(|target| declared.contains(target))
                .collect::<Vec<_>>();
            if kept.is_empty() {
                let why = format!(
                    "{} removed; it had nothing left to work on",
                    gone.join(", ")
                );
                watcher.status = TERMINATED.into();
                watcher.active = false;
                watcher.pending = None;
                watcher.firing.clear();
                watcher.ended = Some(why.clone());
                watcher.ended_at = Some(crate::platform::now_millis());
                ended.push((watcher.watcher_id.clone(), why));
            } else {
                // It stays on the rest; its home flow and covered flows follow them
                let flows = covered_flows(&kept, &governance);
                watcher.config.targets = kept;
                watcher.flows = flows.iter().cloned().collect();
                if let Some(home) = flows.iter().next() {
                    if !flows.contains(&watcher.flow) {
                        watcher.flow = home.clone();
                    }
                }
            }
        }
        Ok(())
    })?;
    for (id, why) in &ended {
        crate::platform::notes::note(
            "FLOW_SUBAGENT_TERMINATED",
            json!({"watcher": id, "reason": why}),
        );
    }
    Ok(ended)
}

/** Run a subagent's actions once: from a person's manual trigger (which may reach beyond its
 * targets for this run only) or from an incident on one of its flows. Actions run for real where
 * Crane has the integration, and each one reports what the service answered or that it is not
 * connected. The model it uses now is handed to the parent session with its messages
 * Input
    - workspace: &Workspace - repository
    - runtime: &Path - runtime directory
    - book: &FlowBook - flow knowledge (the common context and people of its flows)
    - id: &str - subagent
    - by: &str - the person, or incident:ID
    - reason: &str - why
    - beyond: &[String] - targets outside its own (a person's manual trigger only)
    - incident: Option<&Incident> - the incident that started it
 * Output
    - Result<Run, String>
*/
#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    workspace: &Workspace,
    runtime: &Path,
    book: &FlowBook,
    id: &str,
    by: &str,
    reason: &str,
    beyond: &[String],
    incident: Option<&Incident>,
) -> Result<Run, String> {
    let watcher = watch::watchers(runtime)
        .into_iter()
        .find(|watcher| watcher.watcher_id == id)
        .ok_or_else(|| format!("{id} is not a subagent of this machine"))?;
    if status(&watcher) != ACTIVE {
        return Err(format!(
            "{id} is {}; only an active subagent runs",
            status(&watcher)
        ));
    }
    let governance = crate::governance::zones::load(workspace)?;
    let flows = covered_flows(&targets_of(&watcher), &governance);
    // The flow this run is about: the incident's, else its home flow
    let flow = incident
        .map(|incident| incident.flow.clone())
        .or_else(|| flows.iter().next().cloned())
        .unwrap_or_else(|| watcher.flow.clone());
    // The common context of every flow it covers is the subagent's volatile context
    let common = flows
        .iter()
        .filter_map(|name| book.flows.get(name).map(|knowledge| (name, knowledge)))
        .flat_map(|(name, knowledge)| {
            knowledge.context.iter().map(move |item| {
                format!(
                    "[{name} · {}] {}: {}",
                    item.kind.name(),
                    item.title,
                    item.value
                )
            })
        })
        .collect::<Vec<_>>();
    let headline = match incident {
        Some(incident) => format!(
            "{} on flow {}: {}",
            incident.code, incident.flow, incident.summary
        ),
        None => format!(
            "subagent {id} ({}) was triggered by {by}: {reason}",
            targets_of(&watcher).join(", ")
        ),
    };
    let handover = super::ladder::handover(&watcher);
    let connected = crate::integrations::status(workspace);
    let is_connected = |name: &str| connected[name]["connected"] == true;
    let mut trace_files = flows
        .iter()
        .filter_map(|name| book.flows.get(name))
        .filter_map(|knowledge| knowledge.trace.as_ref())
        .flat_map(|trace| trace.files.iter().cloned())
        .collect::<Vec<_>>();
    trace_files.sort();
    trace_files.dedup();
    let job = super::actions::Job {
        workspace,
        flow: &flow,
        watcher: id,
        headline: &headline,
        incident,
        config: &watcher.config,
        trace_files: &trace_files,
    };
    // Messages go last, so they carry the meeting and pull request links the other actions made
    let mut ordered = watcher.config.actions.clone();
    ordered.sort_by_key(|action| action.starts_with("notify_"));
    let mut outcomes = Vec::new();
    let mut links: Vec<String> = Vec::new();
    for action in &ordered {
        let with_links = |text: String| {
            if links.is_empty() {
                text
            } else {
                format!("{text} ({})", links.join(", "))
            }
        };
        let (result, detail): (&str, String) = match action.as_str() {
            "watch_checks" => (
                "RUNS",
                "the checks of its flows run with every background sync".to_string(),
            ),
            "check_metrics" | "create_meeting" | "page_oncall" | "open_pull_request"
            | "review_edits" => {
                let done = match action.as_str() {
                    "check_metrics" => super::actions::check_metrics(&job),
                    "create_meeting" => super::actions::create_meeting(&job),
                    "page_oncall" => super::actions::page_oncall(&job),
                    "open_pull_request" => super::actions::open_pull_request(&job),
                    _ => super::actions::review_edits(&job),
                };
                if let Some(link) = done.link {
                    links.push(link);
                }
                (done.result, done.detail)
            }
            "notify_people" => {
                if is_connected("slack") {
                    let sent = crate::integrations::deliver_now(
                        workspace,
                        "slack",
                        &with_links(format!("Crane: {headline}")),
                    );
                    (
                        "SENT",
                        sent["result"].as_str().unwrap_or_default().to_string(),
                    )
                } else {
                    (
                        "NOT_CONNECTED",
                        "connect Slack on DataSea or with 'crane integrate slack'".to_string(),
                    )
                }
            }
            "notify_parent" => {
                if watcher.parent.session.is_empty() {
                    (
                        "SKIPPED",
                        "a person created it; there is no parent session".to_string(),
                    )
                } else {
                    watch::notify_session(
                        runtime,
                        &watcher.parent.session,
                        &with_links(format!("Subagent {id}: {headline}.{handover}")),
                    )?;
                    ("SENT", format!("session {}", watcher.parent.session))
                }
            }
            "read_jira_ticket" => {
                let key = watcher
                    .config
                    .parameters
                    .get("jira_issue")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match (is_connected("jira"), key.is_empty()) {
                    (false, _) => (
                        "NOT_CONNECTED",
                        "connect Jira on DataSea or with 'crane integrate jira'".to_string(),
                    ),
                    (_, true) => (
                        "SKIPPED",
                        "set parameters.jira_issue to the ticket".to_string(),
                    ),
                    (true, false) => (
                        "READ",
                        format!("{:?}", crate::integrations::find_issue(workspace, key)),
                    ),
                }
            }
            "propose_code_change" => {
                // Without a model of its own, the change is asked of the agent that works on the
                // flow, with the model the subagent's ladder chose
                let branch = watcher.config.branch.clone().unwrap_or_default();
                if watcher.parent.session.is_empty() || branch.is_empty() {
                    ("SKIPPED", "a code change is asked of the parent agent session on the designated branch; this subagent has no parent session or no branch".to_string())
                } else {
                    watch::notify_session(
                        runtime,
                        &watcher.parent.session,
                        &format!("Subagent {id} asks for a code change on branch {branch} for flow {flow}: {headline}.{handover} Commit it there; the subagent opens and reviews the pull request."),
                    )?;
                    (
                        "ASKED",
                        format!(
                            "asked session {} for a change on {branch}",
                            watcher.parent.session
                        ),
                    )
                }
            }
            "write_rca" | "update_flow_context" => {
                let title = if action == "write_rca" {
                    format!("RCA: {headline}")
                } else {
                    format!("Context from {id}")
                };
                let value = match incident {
                    Some(incident) => format!(
                        "{}\n\n{}\n\nFlow context at the time:\n{}",
                        incident.summary,
                        incident.detail,
                        common.join("\n")
                    ),
                    None => format!(
                        "{reason}\n\nFlow context at the time:\n{}",
                        common.join("\n")
                    ),
                };
                let proposal = Proposal {
                    proposal_id: watch::new_id("fpr")?,
                    kind: "context".into(),
                    flow: flow.clone(),
                    payload: json!({"kind": "note", "title": title.chars().take(200).collect::<String>(), "value": value.chars().take(4000).collect::<String>()}),
                    proposed_by: watch::Parent {
                        session: watcher.parent.session.clone(),
                        agent: format!("subagent {id}"),
                        agent_id: id.to_string(),
                        model: watcher.model.model.clone(),
                    },
                    proposed_at: crate::platform::now_millis(),
                    status: "PENDING".into(),
                    decided_by: None,
                    decided_at: None,
                    reason: None,
                };
                watch::save_proposal(workspace, &proposal)?;
                (
                    "PROPOSED",
                    format!(
                        "{} waits for a person ('crane flow proposals approve {}')",
                        proposal.proposal_id, proposal.proposal_id
                    ),
                )
            }
            other => ("SKIPPED", format!("{other} is not an action Crane runs")),
        };
        outcomes.push(json!({"action": action, "result": result, "detail": detail}));
    }
    let run = Run {
        run_id: watch::new_id("run")?,
        by: by.to_string(),
        at: crate::platform::now_millis(),
        reason: reason.to_string(),
        beyond: beyond.to_vec(),
        outcomes,
        model: watcher.model.model.clone(),
    };
    watch::update_watchers(runtime, |all| {
        if let Some(watcher) = all.iter_mut().find(|watcher| watcher.watcher_id == id) {
            watcher.runs.push(run.clone());
            let extra = watcher.runs.len().saturating_sub(MAX_RUNS);
            watcher.runs.drain(..extra);
            watcher.last_run = run.at;
        }
        Ok(())
    })?;
    crate::platform::notes::note(
        "FLOW_SUBAGENT_RUN",
        json!({"flow": flow, "watcher": id, "by": if by.starts_with("incident:") { "incident" } else { "person" }, "beyond": beyond.len(), "actions": run.outcomes.len(), "model": run.model}),
    );
    Ok(run)
}

/** When an incident is raised on a flow: run every active subagent that works on that flow (through
 * a flow or a zone target) and has actions beyond the checks (best effort; failures are skipped)
 * Input
    - workspace: &Workspace - repository
    - runtime: &Path - runtime directory
    - book: &FlowBook - flow knowledge
    - incident: &Incident - the incident
 * Output
    - None
*/
pub(crate) fn on_incident(
    workspace: &Workspace,
    runtime: &Path,
    book: &FlowBook,
    incident: &Incident,
) {
    let Ok(governance) = crate::governance::zones::load(workspace) else {
        return;
    };
    let by = format!("incident:{}", incident.incident_id);
    let responders = watch::watchers(runtime)
        .into_iter()
        .filter(|watcher| {
            status(watcher) == ACTIVE
                && watcher.config.actions.iter().any(|id| id != "watch_checks")
                && covered_flows(&targets_of(watcher), &governance).contains(&incident.flow)
        })
        .collect::<Vec<_>>();
    for responder in &responders {
        let _ = run(
            workspace,
            runtime,
            book,
            &responder.watcher_id,
            &by,
            &incident.summary,
            &[],
            Some(incident),
        );
    }
}

/** The catalog the dashboard and Landscape show: the actions, the model tags and ladder, the caps
 * Input
    - None
 * Output
    - Value
*/
pub(crate) fn catalog() -> Value {
    json!({
        "max_per_flow": MAX_PER_FLOW,
        "max_agent_per_flow": MAX_AGENT_PER_FLOW,
        "max_targets": MAX_TARGETS,
        "checks": watch::CHECKS,
        "ceilings": ["observe", "assisted", "delegated", "autonomous"],
        "tags": super::model::Tag::ALL.iter().map(|tag| tag.name()).collect::<Vec<_>>(),
        "quiet_days": super::ladder::DEFAULT_QUIET_DAYS,
        "actions": ACTIONS.iter().map(|action| json!({
            "id": action.id, "label": action.label,
            "integration": action.integration, "ceiling": action.ceiling.name(), "runs": action.runs,
        })).collect::<Vec<_>>(),
    })
}

/** The integrations configured on this machine, by name, with whether each is connected
 * Input
    - workspace: &Workspace - repository
 * Output
    - BTreeMap<String, bool>
*/
pub(crate) fn connections(workspace: &Workspace) -> BTreeMap<String, bool> {
    // Connected means its settings and every credential that applies are on this machine
    let status = crate::integrations::status(workspace);
    let whatsapp = crate::integrations::load(workspace, "whatsapp").is_some();
    [
        "slack",
        "jira",
        "github",
        "whatsapp",
        "datadog",
        "grafana",
        "google_meet",
        "oncall",
    ]
    .iter()
    .map(|name| {
        let connected = if *name == "whatsapp" {
            whatsapp
        } else {
            status[*name]["connected"] == true
        };
        (name.to_string(), connected)
    })
    .collect()
}

/** Check from this machine that every address in a configuration answers, before it is kept
 * Input
    - config: &SubagentConfig - configuration
 * Output
    - Result<Vec<String>, String> - what answered, or every address that does not
*/
pub(crate) fn check_addresses(config: &SubagentConfig) -> Result<Vec<String>, String> {
    let addresses =
        crate::platform::probe::urls_in(&serde_json::to_value(config).unwrap_or(Value::Null));
    let mut answered = Vec::new();
    let mut failed = Vec::new();
    for url in addresses.iter().take(20) {
        match crate::platform::probe::check(url) {
            Ok(answer) => answered.push(answer),
            Err(error) => failed.push(error),
        }
    }
    if failed.is_empty() {
        Ok(answered)
    } else {
        Err(format!(
            "nothing was kept: an address in the configuration does not point to a service\n- {}",
            failed.join("\n- ")
        ))
    }
}
