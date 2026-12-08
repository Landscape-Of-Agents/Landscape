// The model ladder of a subagent: which of the organization's models it uses, and how that changes.
//
// Crane calls no model. A subagent's model is chosen here, recorded on the subagent, shown in
// Landscape and on DataSea, and handed to whatever agent works for it: the parent session is told
// to use it (notify_parent, propose_code_change), and 'crane flow scenarios implement --model'
// passes it to the agent that writes tests.
//
// The ladder follows the model tags of .crane/flows.json (strong, frontier, light; flow/model.rs):
//
//   - a subagent starts on strong, the strongest tag, when it is approved;
//   - after quiet_days days (7 unless a person sets it) with no incident on any flow it works on,
//     it steps down one tag: strong, then frontier, then light, where it stays;
//   - an incident on any of its flows sends it straight back to strong, and the quiet days count
//     again from that incident.
//
// The model is the first available model of the subagent's tag, in the organization's order,
// among the models it may use (its configuration's list; empty: every tagged model). When none
// has that tag, the nearest tag is used (the stronger one on a tie). A person may pin one model:
// the ladder still moves, so unpinning resumes it. Untagged and unavailable models are never
// chosen. Each change is kept as a step (the latest MAX_STEPS) so a person sees why.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::model::{FlowBook, ModelEntry, Tag};
use super::subagent::{self, SubagentConfig};
use super::watch::{self, Incident, Watcher};
use crate::governance::workspace::Workspace;

/** Days without an incident before a subagent steps down one tag, unless a person sets it */
pub(crate) const DEFAULT_QUIET_DAYS: u32 = 7;

/** Most quiet days a person may set */
pub(crate) const MAX_QUIET_DAYS: u32 = 365;

/** One day in milliseconds */
const DAY_MS: u64 = 86_400_000;

/** Most ladder steps kept per subagent */
const MAX_STEPS: usize = 20;

/** One change of a subagent's model
 * Fields
    - at: u64 - Unix milliseconds
    - level: Option<Tag> - the tag it moved to
    - model: Option<String> - the model it uses from then on (None: no model may be used)
    - why: String - started, an incident, quiet days, a pin, or the allowed models changed
*/
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ModelStep {
    pub(crate) at: u64,
    pub(crate) level: Option<Tag>,
    pub(crate) model: Option<String>,
    pub(crate) why: String,
}

/** Where a subagent stands on its ladder
 * Fields
    - level: Option<Tag> - its tag now (None: not started, before its approval)
    - since: u64 - Unix milliseconds it reached this tag, or of the last incident (the quiet days
      count from here)
    - model: Option<String> - the model it uses now
    - provider: Option<String> - that model's provider
    - tag: Option<Tag> - that model's tag (it differs from level when no allowed model has it)
    - steps: Vec<ModelStep> - its latest changes, oldest first
*/
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ModelState {
    pub(crate) level: Option<Tag>,
    pub(crate) since: u64,
    pub(crate) model: Option<String>,
    pub(crate) provider: Option<String>,
    pub(crate) tag: Option<Tag>,
    pub(crate) steps: Vec<ModelStep>,
}

impl ModelState {
    /** Whether the ladder never started (so it is left out of the stored subagent)
     * Input
        - None (uses self)
     * Output
        - bool
    */
    pub(crate) fn is_empty(&self) -> bool {
        self.level.is_none() && self.steps.is_empty()
    }
}

/** The models a subagent may use: available, tagged, and in its configuration's list (an empty
 * list allows every one), in the organization's order
 * Input
    - book: &FlowBook - the organization's models
    - config: &SubagentConfig - the subagent's configuration
 * Output
    - Vec<&ModelEntry>
*/
pub(crate) fn candidates<'a>(book: &'a FlowBook, config: &SubagentConfig) -> Vec<&'a ModelEntry> {
    book.models
        .iter()
        .filter(|entry| entry.available && entry.tag.is_some())
        .filter(|entry| {
            config.models.is_empty()
                || config
                    .models
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(&entry.model))
        })
        .collect()
}

/** The quiet days of a configuration (the default when unset)
 * Input
    - config: &SubagentConfig - configuration
 * Output
    - u32
*/
pub(crate) fn quiet_days(config: &SubagentConfig) -> u32 {
    config.quiet_days.unwrap_or(DEFAULT_QUIET_DAYS)
}

/** Where the ladder goes next, from where it stands, the latest incident on its flows, and the
 * time; None when it stays
 * Input
    - state: &ModelState - where it stands
    - last_incident: Option<u64> - Unix milliseconds of the latest incident on any of its flows
    - quiet_days: u32 - days without an incident per step down
    - now: u64 - Unix milliseconds
 * Output
    - Option<(Tag, u64, String)> - the new tag, when the quiet days count from, and why
*/
pub(crate) fn next_level(
    state: &ModelState,
    last_incident: Option<u64>,
    quiet_days: u32,
    now: u64,
) -> Option<(Tag, u64, String)> {
    let Some(level) = state.level else {
        return Some((Tag::Strong, now, "started on the strongest tag".to_string()));
    };
    if let Some(at) = last_incident.filter(|at| *at > state.since) {
        return Some((
            Tag::Strong,
            at,
            if level == Tag::Strong {
                "an incident: it stays strong and the quiet days count again".to_string()
            } else {
                format!("an incident: back to strong from {}", level.name())
            },
        ));
    }
    let lighter = level.lighter()?;
    let quiet = u64::from(quiet_days.max(1)) * DAY_MS;
    (now.saturating_sub(state.since) >= quiet).then(|| {
        (
            lighter,
            now,
            format!(
                "{quiet_days} day(s) without an incident: down from {}",
                level.name()
            ),
        )
    })
}

/** The model for a tag among the candidates: a pinned one when it is a candidate, else the first
 * of that tag, else the first of the nearest tag (the stronger one on a tie)
 * Input
    - level: Tag - the subagent's tag
    - candidates: &[&ModelEntry] - the models it may use, in the organization's order
    - pinned: Option<&str> - a model a person pinned
 * Output
    - Option<&ModelEntry>
*/
pub(crate) fn pick<'a>(
    level: Tag,
    candidates: &[&'a ModelEntry],
    pinned: Option<&str>,
) -> Option<&'a ModelEntry> {
    if let Some(pinned) = pinned {
        if let Some(entry) = candidates
            .iter()
            .find(|entry| entry.model.eq_ignore_ascii_case(pinned))
        {
            return Some(entry);
        }
    }
    candidates
        .iter()
        .filter_map(|entry| entry.tag.map(|tag| (tag, *entry)))
        .min_by_key(|(tag, _)| (tag.rank().abs_diff(level.rank()), tag.rank()))
        .map(|(_, entry)| entry)
}

/** Move a subagent's ladder to now: the level from its incidents and quiet days, and the model for
 * that level from the models it may use. A step is recorded when the level or the model changes
 * Input
    - state: &mut ModelState - its ladder
    - book: &FlowBook - the organization's models
    - config: &SubagentConfig - its configuration (models, pinned_model, quiet_days)
    - last_incident: Option<u64> - the latest incident on its flows
    - now: u64 - Unix milliseconds
 * Output
    - Option<ModelStep> - the step recorded, when something changed
*/
pub(crate) fn advance(
    state: &mut ModelState,
    book: &FlowBook,
    config: &SubagentConfig,
    last_incident: Option<u64>,
    now: u64,
) -> Option<ModelStep> {
    let mut why = None;
    if let Some((level, since, reason)) = next_level(state, last_incident, quiet_days(config), now)
    {
        let moved = state.level != Some(level);
        state.level = Some(level);
        state.since = since;
        if moved {
            why = Some(reason);
        }
    }
    let level = state.level.unwrap_or(Tag::Strong);
    let chosen = pick(
        level,
        &candidates(book, config),
        config.pinned_model.as_deref(),
    );
    let model = chosen.map(|entry| entry.model.clone());
    if model != state.model {
        why.get_or_insert_with(|| match (&model, config.pinned_model.as_deref()) {
            (Some(model), Some(pinned)) if model.eq_ignore_ascii_case(pinned) => {
                format!("pinned to {model}")
            }
            (None, _) => "no allowed model is available and tagged".to_string(),
            _ => "the models it may use changed".to_string(),
        });
    }
    state.model = model;
    state.provider = chosen.map(|entry| entry.provider.clone());
    state.tag = chosen.and_then(|entry| entry.tag);
    let why = why?;
    let step = ModelStep {
        at: now,
        level: state.level,
        model: state.model.clone(),
        why,
    };
    state.steps.push(step.clone());
    let extra = state.steps.len().saturating_sub(MAX_STEPS);
    state.steps.drain(..extra);
    Some(step)
}

/** The latest incident on any of the given flows
 * Input
    - incidents: &[Incident] - this machine's incidents
    - flows: &BTreeSet<String> - the flows a subagent works on
 * Output
    - Option<u64> - Unix milliseconds
*/
pub(crate) fn last_incident(incidents: &[Incident], flows: &BTreeSet<String>) -> Option<u64> {
    incidents
        .iter()
        .filter(|incident| flows.contains(&incident.flow))
        .map(|incident| incident.raised_at)
        .max()
}

/** One sentence for the agent that works for a subagent: the model to use
 * Input
    - watcher: &Watcher - subagent
 * Output
    - String - empty when it has no model
*/
pub(crate) fn handover(watcher: &Watcher) -> String {
    match (&watcher.model.model, watcher.model.tag) {
        (Some(model), Some(tag)) => format!(" Use the model {model} (tagged {}).", tag.name()),
        (Some(model), None) => format!(" Use the model {model}."),
        _ => String::new(),
    }
}

/** Bring every subagent of this machine up to date: the flows its targets cover now (governance may
 * have changed), and, for an active one, its ladder. A ladder step is noted
 * Input
    - workspace: &Workspace - repository
    - runtime: &Path - runtime directory
    - book: &FlowBook - the organization's models
    - now: u64 - Unix milliseconds
 * Output
    - Result<usize, String> - how many ladders moved
*/
pub(crate) fn refresh_all(
    workspace: &Workspace,
    runtime: &Path,
    book: &FlowBook,
    now: u64,
) -> Result<usize, String> {
    if !watch::watchers(runtime).iter().any(subagent::holds_place) {
        return Ok(0);
    }
    let governance = crate::governance::zones::load(workspace)?;
    let incidents = watch::incidents(runtime);
    let mut moved = Vec::new();
    watch::update_watchers(runtime, |all| {
        for watcher in all
            .iter_mut()
            .filter(|watcher| subagent::holds_place(watcher))
        {
            let flows = subagent::covered_flows(&subagent::targets_of(watcher), &governance);
            watcher.flows = flows.iter().cloned().collect();
            if let Some(home) = flows.iter().next() {
                if !flows.contains(&watcher.flow) {
                    watcher.flow = home.clone();
                }
            }
            if subagent::status(watcher) != subagent::ACTIVE {
                continue;
            }
            let config = watcher.config.clone();
            if let Some(step) = advance(
                &mut watcher.model,
                book,
                &config,
                last_incident(&incidents, &flows),
                now,
            ) {
                moved.push((watcher.watcher_id.clone(), step));
            }
        }
        Ok(())
    })?;
    for (id, step) in &moved {
        crate::platform::notes::note(
            "FLOW_SUBAGENT_MODEL",
            json!({"watcher": id, "level": step.level.map(Tag::name), "model": step.model, "why": step.why}),
        );
    }
    Ok(moved.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /** A model entry for the tests
     * Input
        - model: &str - id
        - tag: Option<Tag> - tag
        - available: bool - available
     * Output
        - ModelEntry
    */
    fn entry(model: &str, tag: Option<Tag>, available: bool) -> ModelEntry {
        ModelEntry {
            provider: "claude".into(),
            model: model.into(),
            tag,
            tier: None,
            available,
        }
    }

    /** A book with one model of each tag, an untagged one, and an unavailable strong one
     * Input
        - None
     * Output
        - FlowBook
    */
    fn book() -> FlowBook {
        FlowBook {
            models: vec![
                entry("off-strong", Some(Tag::Strong), false),
                entry("big", Some(Tag::Strong), true),
                entry("mid", Some(Tag::Frontier), true),
                entry("small", Some(Tag::Light), true),
                entry("plain", None, true),
            ],
            ..FlowBook::default()
        }
    }

    /** Check the ladder: strong at the start, one tag down per quiet period, back to strong on an
     * incident, light at the bottom
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn the_ladder_steps_down_when_quiet_and_up_on_an_incident() {
        let book = book();
        let config = SubagentConfig::default();
        let mut state = ModelState::default();
        let day = DAY_MS;
        let start = 10 * day;
        let step = advance(&mut state, &book, &config, None, start).expect("it starts");
        assert_eq!(step.level, Some(Tag::Strong));
        assert_eq!(state.model.as_deref(), Some("big"));

        // Six quiet days: nothing; seven: frontier; seven more: light; then it stays light
        assert!(advance(&mut state, &book, &config, None, start + 6 * day).is_none());
        advance(&mut state, &book, &config, None, start + 7 * day).expect("down");
        assert_eq!(
            (state.level, state.model.as_deref()),
            (Some(Tag::Frontier), Some("mid"))
        );
        advance(&mut state, &book, &config, None, start + 14 * day).expect("down");
        assert_eq!(state.model.as_deref(), Some("small"));
        assert!(advance(&mut state, &book, &config, None, start + 40 * day).is_none());

        // An incident: back to strong, and the quiet days count from the incident
        let incident = start + 41 * day;
        advance(&mut state, &book, &config, Some(incident), incident + 1).expect("up");
        assert_eq!(
            (state.level, state.model.as_deref()),
            (Some(Tag::Strong), Some("big"))
        );
        assert_eq!(state.since, incident);
        assert!(advance(
            &mut state,
            &book,
            &config,
            Some(incident),
            incident + 6 * day
        )
        .is_none());
        assert_eq!(state.steps.len(), 4, "{:?}", state.steps);
    }

    /** Check the choice of model: the allowed list, the nearest tag when one is missing, pins, and
     * that untagged or unavailable models are never chosen
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn the_model_comes_from_the_allowed_tagged_ones() {
        let book = book();
        let only_light = SubagentConfig {
            models: vec!["small".into(), "plain".into(), "off-strong".into()],
            ..SubagentConfig::default()
        };
        let allowed = candidates(&book, &only_light);
        assert_eq!(
            allowed
                .iter()
                .map(|entry| entry.model.as_str())
                .collect::<Vec<_>>(),
            ["small"]
        );
        assert_eq!(pick(Tag::Strong, &allowed, None).unwrap().model, "small");

        let all = candidates(&book, &SubagentConfig::default());
        let no_frontier = all
            .iter()
            .copied()
            .filter(|entry| entry.tag != Some(Tag::Frontier))
            .collect::<Vec<_>>();
        assert_eq!(
            pick(Tag::Frontier, &no_frontier, None).unwrap().model,
            "big",
            "the stronger tag wins a tie"
        );
        assert_eq!(
            pick(Tag::Strong, &all, Some("small")).unwrap().model,
            "small"
        );
        assert_eq!(pick(Tag::Strong, &all, Some("plain")).unwrap().model, "big");

        // A pin moves the model, not the ladder
        let pinned = SubagentConfig {
            pinned_model: Some("mid".into()),
            ..SubagentConfig::default()
        };
        let mut state = ModelState::default();
        advance(&mut state, &book, &pinned, None, 1);
        assert_eq!(
            (state.level, state.model.as_deref()),
            (Some(Tag::Strong), Some("mid"))
        );

        // No usable model at all: the ladder still runs, with no model to hand over
        let none = SubagentConfig {
            models: vec!["plain".into()],
            ..SubagentConfig::default()
        };
        let mut state = ModelState::default();
        let step = advance(&mut state, &book, &none, None, 1).unwrap();
        assert_eq!((step.level, step.model), (Some(Tag::Strong), None));
    }

    /** Check the quiet days a person sets
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn quiet_days_can_be_set() {
        let state = ModelState {
            level: Some(Tag::Strong),
            since: 0,
            ..ModelState::default()
        };
        assert!(next_level(&state, None, 2, DAY_MS).is_none());
        assert_eq!(
            next_level(&state, None, 2, 2 * DAY_MS).unwrap().0,
            Tag::Frontier
        );
        assert_eq!(
            next_level(&state, None, DEFAULT_QUIET_DAYS, 6 * DAY_MS),
            None
        );
    }
}
