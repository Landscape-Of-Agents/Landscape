// The one read-only resolver every client uses: 'crane context' and 'crane anchor show' (CLI), the
// agent hooks and 'crane-request anchor' (agents), and Landscape (the editor). Given an anchor id, a
// symbol, a cursor or range, or a proposed edit, it answers with the governing anchors: their
// reviewed meaning, binding and review state, the facts extracted from the code as it is now (each
// with an evidence reference), the tests, and the access derived at request time from the same
// guard the hooks enforce (scope::Boundary), with the rule that decides it. Nothing is cached
// between requests except per-file extraction (index.rs); a lookup never needs the network.
//
// Results are filtered for the viewer: a session whose mode is observe, or that works in a
// restricted zone, gets no table names, literal values (never stored anyway), or test
// descriptions; a viewer that may not read a file gets no facts from it. Text is budgeted
// (initially 300 tokens for routine guidance, estimated as characters / 4 and labeled as an
// estimate); restrictions and the access line are never cut.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{json, Value};

use super::draft::{self, At};
use super::extract::{Entity, EntityKind, Fact};
use super::index::{self, Index, Overlay};
use super::model::{Anchor, Book, Draft, Mode, Version, CONTRACT};
use super::resolve::{resolve, BindingState, Resolution, ReviewState};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::governance::zones::Criticality;
use crate::scope::{Access, Boundary, Request};
use crate::telemetry::model::Decision;

/** Default token budget of routine guidance */
pub(crate) const DEFAULT_BUDGET: usize = 300;

/** Who is asking
 * Fields
    - agent: bool - an agent session (filtered for its privileges) rather than a person
    - session: Option<String> - session id
    - task: Option<String> - task id (MER-184)
    - agent_name: Option<String> - provider
    - mode: String - autonomy mode access is decided in
*/
#[derive(Debug, Clone)]
pub(crate) struct Viewer {
    pub(crate) agent: bool,
    pub(crate) session: Option<String>,
    pub(crate) task: Option<String>,
    pub(crate) agent_name: Option<String>,
    pub(crate) mode: String,
}

impl Default for Viewer {
    /** A person at the terminal, in the default delegated mode
     * Input
        - None
     * Output
        - Viewer
    */
    fn default() -> Self {
        Self {
            agent: false,
            session: None,
            task: None,
            agent_name: None,
            mode: "delegated".into(),
        }
    }
}

/** What is asked about
 * Variants
    - Anchor(id) - an anchor by id
    - At(at) - a cursor, a range, or a symbol
    - Proposed(path, text) - a proposed new content of a file
*/
#[derive(Debug, Clone)]
pub(crate) enum Ask {
    Anchor(String),
    At(At),
    Proposed(String, String),
}

/** An answer: the typed payload and the compact text, describing the same result
 * Fields
    - data: Value - the payload (contract crane-anchor/v1)
    - text: String - the compact text
    - codes: Vec<String> - reason codes, deterministic order
    - outcome: &'static str - RESOLVED, STALE, UNRESOLVED, PENDING, NONE, or DENIED
*/
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    pub(crate) data: Value,
    pub(crate) text: String,
    pub(crate) codes: Vec<String>,
    pub(crate) outcome: &'static str,
}

/** One reviewed anchor resolved against the index
 * Fields
    - anchor: &'a Anchor - anchor
    - version: &'a Version - its current version
    - resolution: Resolution<'a> - where its code is and whether its review holds
*/
pub(crate) struct Bound<'a> {
    pub(crate) anchor: &'a Anchor,
    pub(crate) version: &'a Version,
    pub(crate) resolution: Resolution<'a>,
}

/** Resolve every active anchor of a store
 * Input
    - book: &'a Book - store
    - index: &'a Index - index
 * Output
    - Vec<Bound<'a>> in id order
*/
pub(crate) fn bind_all<'a>(book: &'a Book, index: &'a Index) -> Vec<Bound<'a>> {
    book.ordered()
        .into_iter()
        .filter(|anchor| anchor.retired.is_none())
        .filter_map(|anchor| {
            let version = anchor.current()?;
            Some(Bound {
                anchor,
                version,
                resolution: resolve(&version.binding, &version.carry, index),
            })
        })
        .collect()
}

/** Estimate the tokens of a text, conservatively (one token per four characters, rounded up)
 * Input
    - text: &str - text
 * Output
    - usize
*/
pub(crate) fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/** The access an agent would have to an entity's lines now, from the guard
 * Fields
    - read: bool - reading the file is allowed
    - edit: bool - changing the lines is allowed without a person
    - decision: Decision - the guard's decision for the change
    - rule_id: Option<String> - the deciding rule (a selection, zone, flow, or rule code)
    - rules: Vec<String> - every rule code
    - reasons: Vec<String> - the guard's explanations
    - obligation: Option<String> - a target selection requires the lines to change
    - protections: Vec<String> - preserve selections covering the lines
    - targets: Vec<String> - target selections covering the lines
*/
#[derive(Debug, Clone)]
pub(crate) struct AccessView {
    pub(crate) read: bool,
    pub(crate) edit: bool,
    pub(crate) decision: Decision,
    pub(crate) rule_id: Option<String>,
    pub(crate) rules: Vec<String>,
    pub(crate) reasons: Vec<String>,
    pub(crate) obligation: Option<String>,
    pub(crate) protections: Vec<String>,
    pub(crate) targets: Vec<String>,
}

/** Decide access to lines of a file through the guard, as an agent in a mode would meet it
 * Input
    - boundary: &Boundary - the trusted boundary
    - path: &str - repository-relative file
    - lines: (usize, usize) - first and last line
    - mode: &str - autonomy mode
 * Output
    - AccessView
*/
pub(crate) fn access(
    boundary: &Boundary,
    path: &str,
    lines: (usize, usize),
    mode: &str,
) -> AccessView {
    let target = boundary
        .workspace
        .root
        .join(path)
        .to_string_lossy()
        .to_string();
    let write = boundary.decide(&Request {
        access: Access::Write,
        target: target.clone(),
        lines: Some(lines),
        mode: mode.into(),
    });
    let read = boundary.decide(&Request {
        access: Access::Read,
        target,
        lines: None,
        mode: mode.into(),
    });
    let overlapping = |operation: crate::selection::registry::Operation| {
        boundary
            .state
            .registry
            .selections
            .iter()
            .filter(|record| {
                record.operation == operation
                    && record.status == crate::selection::registry::Status::Active
            })
            .filter(|record| {
                record.current.span.path == path
                    && record.current.span.start_line <= lines.1
                    && record.current.span.end_line >= lines.0
            })
            .map(|record| record.id.clone())
            .collect::<Vec<_>>()
    };
    let targets = overlapping(crate::selection::registry::Operation::Target);
    // A preserved selection covering these lines denies a change that reaches them (the guard
    // decides that from the edit itself, so a request without content is told here). The one
    // existing exception stays: a target nested inside the protection that covers these lines
    let span_of = |id: &str| {
        boundary
            .state
            .registry
            .selections
            .iter()
            .find(|record| record.id == id)
            .map(|record| (record.current.span.start_line, record.current.span.end_line))
    };
    let protections = overlapping(crate::selection::registry::Operation::Preserve)
        .into_iter()
        .filter(|id| {
            let Some((outer_start, outer_end)) = span_of(id) else {
                return true;
            };
            !targets
                .iter()
                .filter_map(|target| span_of(target))
                .any(|(start, end)| {
                    start > outer_start && end < outer_end && start <= lines.0 && end >= lines.1
                })
        })
        .collect::<Vec<_>>();
    let (mut decision, mut rules, mut reasons, selections, zones) = match &write {
        Ok(outcome) => (
            outcome.decided.verdict.decision,
            outcome
                .decided
                .rules
                .iter()
                .map(|rule| rule.to_string())
                .collect::<Vec<_>>(),
            outcome.decided.verdict.reasons.clone(),
            outcome.decided.selections.clone(),
            outcome.decided.zones.clone(),
        ),
        Err(error) => (
            Decision::Error,
            vec!["ACCESS_UNDECIDED".to_string()],
            vec![error.clone()],
            Vec::new(),
            Vec::new(),
        ),
    };
    if let (Some(id), Decision::Allow) = (protections.first(), decision) {
        decision = Decision::Deny;
        rules.push("PRESERVED_SELECTION".into());
        reasons.push(format!("preserved selection {id} covers these lines; they must stay as they were at its checkpoint"));
    }
    // The rule that decides: a protection first, then the guard's own rule for a refusal,
    // then the selection the lines fall in
    let rule_id = protections
        .first()
        .map(|id| format!("selection:{id}"))
        .or_else(|| {
            (decision != Decision::Allow)
                .then(|| rules.first().cloned().or_else(|| zones.first().cloned()))
                .flatten()
        })
        .or_else(|| selections.first().map(|id| format!("selection:{id}")));
    AccessView {
        read: read.as_ref().is_ok_and(|outcome| {
            !matches!(
                outcome.decided.verdict.decision,
                Decision::Deny | Decision::Quarantine | Decision::Error
            )
        }),
        edit: decision == Decision::Allow,
        decision,
        rule_id,
        rules,
        reasons,
        obligation: targets
            .first()
            .map(|id| format!("selection:{id} requires this code to change (target)")),
        protections,
        targets,
    }
}

/** Whether a viewer may read a file (the guard's read decision)
 * Input
    - boundary: &Boundary - boundary
    - path: &str - file
    - mode: &str - autonomy mode
 * Output
    - bool
*/
fn access_of(boundary: &Boundary, path: &str, mode: &str) -> bool {
    boundary
        .decide(&Request {
            access: Access::Read,
            target: boundary
                .workspace
                .root
                .join(path)
                .to_string_lossy()
                .to_string(),
            lines: None,
            mode: mode.into(),
        })
        .is_ok_and(|outcome| {
            !matches!(
                outcome.decided.verdict.decision,
                Decision::Deny | Decision::Quarantine | Decision::Error
            )
        })
}

/** Report whether a viewer is low-privileged for a file: an agent in observe mode, or in a
 * restricted zone
 * Input
    - boundary: &Boundary - boundary (zone limits)
    - viewer: &Viewer - who asks
    - path: &str - file
 * Output
    - bool
*/
fn low_privilege(boundary: &Boundary, viewer: &Viewer, path: &str) -> bool {
    viewer.agent
        && (viewer.mode == "observe"
            || boundary
                .enforcement
                .limits
                .get(path)
                .is_some_and(|limit| limit.criticality >= Criticality::Restricted))
}

/** Evidence references: one id per distinct span, in path and line order
 * Fields
    - spans: BTreeMap<(String, usize, usize), String> - span to reference
*/
#[derive(Default)]
struct Evidence {
    spans: BTreeMap<(String, usize, usize), String>,
}

impl Evidence {
    /** The reference of a span, assigning the next one when new
     * Input
        - path: &str - file
        - start: usize - first line
        - end: usize - last line
     * Output
        - String such as "span-3"
    */
    fn reference(&mut self, path: &str, start: usize, end: usize) -> String {
        let next = self.spans.len() + 1;
        self.spans
            .entry((path.to_string(), start, end))
            .or_insert_with(|| format!("span-{next}"))
            .clone()
    }

    /** The references as JSON
     * Input
        - None (uses self)
     * Output
        - Vec<Value>
    */
    fn list(&self) -> Vec<Value> {
        let mut list = self
            .spans
            .iter()
            .map(|((path, start, end), id)| json!({"ref": id, "path": path, "start_line": start, "end_line": end}))
            .collect::<Vec<_>>();
        list.sort_by_key(|value| {
            value["ref"]
                .as_str()
                .and_then(|id| id.trim_start_matches("span-").parse::<u64>().ok())
                .unwrap_or(0)
        });
        list
    }
}

/** Fact kinds shown to an agent first, in this order */
const FACT_ORDER: &[&str] = &[
    "reads",
    "writes",
    "side_effect",
    "queries",
    "calls",
    "route",
    "handler",
    "middleware",
    "operation",
    "table",
    "parameter",
    "dialect",
    "returns",
    "param",
    "member",
    "value",
    "references",
];

/** Order facts for display: by kind priority, then value
 * Input
    - facts: &[Fact] - facts
 * Output
    - Vec<&Fact>
*/
fn ordered_facts(facts: &[Fact]) -> Vec<&Fact> {
    let mut list = facts.iter().collect::<Vec<_>>();
    list.sort_by_key(|fact| {
        (
            FACT_ORDER
                .iter()
                .position(|kind| *kind == fact.kind)
                .unwrap_or(usize::MAX),
            fact.value.clone(),
        )
    });
    list
}

/** The display header of an entity: "EscalationService.canEscalate(ticket, now) → boolean"
 * Input
    - entity: Option<&Entity> - the entity now
    - version: Option<&Version> - the reviewed version (used when the entity is not bound)
 * Output
    - String
*/
fn header(entity: Option<&Entity>, version: Option<&Version>) -> String {
    match entity {
        Some(entity) if matches!(entity.kind, EntityKind::Function | EntityKind::Method) => {
            let returns = entity
                .facts
                .iter()
                .find(|fact| fact.kind == "returns")
                .map(|fact| format!(" → {}", fact.value))
                .unwrap_or_default();
            format!(
                "{}({}){returns}",
                entity.qualified,
                entity.params.join(", ")
            )
        }
        Some(entity) => format!("{} {}", entity.kind.name(), entity.qualified),
        None => version.map_or_else(String::new, |version| {
            format!(
                "{} {} (last known)",
                version.binding.kind.name(),
                version.binding.qualified
            )
        }),
    }
}

/** The policy state of an anchor: guidance, or a protect/target request and whether it is in force
 * Input
    - anchor: &Anchor - anchor
    - version: &Version - current version
 * Output
    - Value {mode, state, selection_id}
*/
fn policy_state(anchor: &Anchor, version: &Version) -> Value {
    if version.intent.mode == Mode::Guidance {
        return json!({"mode": "guidance", "state": "NONE", "selection_id": null});
    }
    match anchor
        .policies
        .iter()
        .rev()
        .find(|link| link.mode == version.intent.mode)
    {
        Some(link) => {
            json!({"mode": version.intent.mode, "state": "ACTIVE", "selection_id": link.selection_id, "approved_by": link.approved_by})
        }
        None => {
            json!({"mode": version.intent.mode, "state": "PENDING_APPROVAL", "selection_id": null})
        }
    }
}

/** Everything one rendered result needs
 * Fields
    - boundary: &'a Boundary - boundary
    - index: &'a Index - index
    - viewer: &'a Viewer - who asks
    - evidence: Evidence - evidence references
    - trusted: Vec<String> - trusted signer keys (attestation checks)
    - readable: BTreeMap<String, bool> - whether the viewer may read each file asked so far (one
      guard decision per file per lookup; never kept between lookups)
*/
struct Renderer<'a> {
    boundary: &'a Boundary,
    index: &'a Index,
    viewer: &'a Viewer,
    evidence: Evidence,
    trusted: Vec<String>,
    readable: BTreeMap<String, bool>,
}

impl Renderer<'_> {
    /** Render the facts of an entity for this viewer
     * Input
        - entity: &Entity - entity
        - low: bool - low privilege (tables and literal values hidden)
     * Output
        - (Vec<Value>, usize) facts and how many were hidden
    */
    fn facts(&mut self, entity: &Entity, low: bool) -> (Vec<Value>, usize) {
        let mut hidden = 0;
        let mut list = Vec::new();
        for fact in ordered_facts(&entity.facts) {
            if matches!(fact.kind.as_str(), "param" | "member" | "references") {
                continue;
            }
            let names_tables = matches!(fact.kind.as_str(), "table" | "queries" | "value")
                || (fact.kind == "side_effect"
                    && ["insert ", "update ", "delete "]
                        .iter()
                        .any(|prefix| fact.value.starts_with(prefix)));
            if low && names_tables {
                hidden += 1;
                continue;
            }
            let reference =
                self.evidence
                    .reference(&fact.span.path, fact.span.start_line, fact.span.end_line);
            let mut value = json!({
                "kind": fact.kind, "value": fact.value, "origin": "extracted", "revision": self.index.revision,
                "evidence_ref": reference, "resolution": fact.resolution,
            });
            if let Some(note) = &fact.note {
                value["note"] = json!(note);
            }
            list.push(value);
        }
        (list, hidden)
    }

    /** Render the tests of an anchored entity: the authored ones (resolved in the index) and the
     * ones found calling it (labeled as discovered, not reviewed)
     * Input
        - names: &[String] - authored test names
        - entity: Option<&Entity> - entity
        - low: bool - descriptions hidden
     * Output
        - Vec<Value>
    */
    fn tests(&mut self, names: &[String], entity: Option<&Entity>, low: bool) -> Vec<Value> {
        let mut list = Vec::new();
        let mut seen = BTreeSet::new();
        for (position, name) in names.iter().enumerate() {
            seen.insert(name.clone());
            let found = self.index.test_named(name);
            list.push(json!({
                "id": format!("test-{}", position + 1),
                "name": if low { Value::Null } else { json!(name) },
                "origin": "authored",
                "resolution": if found.is_some() { "RESOLVED" } else { "UNRESOLVED" },
                "evidence_ref": found.map(|test| self.evidence.reference(&test.path, test.start_line, test.end_line)),
                "note": if found.is_none() { json!("no test with this name was found in the index") } else { Value::Null },
            }));
        }
        if let Some(entity) = entity {
            for test in self.index.tests_of(entity) {
                if seen.insert(test.name.clone()) {
                    let reference =
                        self.evidence
                            .reference(&test.path, test.start_line, test.end_line);
                    list.push(json!({
                        "id": format!("test-{}", list.len() + 1),
                        "name": if low { Value::Null } else { json!(test.name) },
                        "origin": "discovered",
                        "resolution": "RESOLVED",
                        "evidence_ref": reference,
                        "note": "calls the entity; found by the analyzer, not reviewed",
                    }));
                }
            }
        }
        list
    }

    /** Render one anchored (or unanchored) entity as the contract's lookup object
     * Input
        - bound: Option<&Bound> - the reviewed anchor, None for an entity without one
        - draft: Option<&Draft> - a pending draft of it
        - entity: Option<&Entity> - the entity now
     * Output
        - Value
    */
    fn one(
        &mut self,
        bound: Option<&Bound>,
        draft: Option<&Draft>,
        entity: Option<&Entity>,
    ) -> Value {
        let version = bound.map(|bound| bound.version);
        let path = entity
            .map(|entity| entity.path.clone())
            .or_else(|| version.map(|version| version.binding.locator.path.clone()))
            .or_else(|| draft.map(|draft| draft.binding.locator.path.clone()))
            .unwrap_or_default();
        let lines = entity
            .map(|entity| (entity.start_line, entity.end_line))
            .or_else(|| {
                version.map(|version| {
                    (
                        version.binding.locator.start_line,
                        version.binding.locator.end_line,
                    )
                })
            })
            .unwrap_or((1, 1));
        let access = access(self.boundary, &path, lines, &self.viewer.mode);
        self.readable.insert(path.clone(), access.read);
        let low = low_privilege(self.boundary, self.viewer, &path);
        let (facts, hidden) = match entity {
            Some(entity) if access.read => self.facts(entity, low),
            Some(_) => (Vec::new(), entity.map_or(0, |entity| entity.facts.len())),
            None => (Vec::new(), 0),
        };
        let (binding, review, reasons, candidates) = match (bound, draft) {
            (Some(bound), _) => (
                json!(bound.resolution.binding),
                json!(bound.resolution.review),
                bound.resolution.reasons.iter().map(|reason| json!({"code": reason.code, "message": reason.message})).collect::<Vec<_>>(),
                bound.resolution.candidates.iter().map(|candidate| json!({"path": candidate.path, "qualified": candidate.qualified, "kind": candidate.kind, "start_line": candidate.start_line})).collect::<Vec<_>>(),
            ),
            (None, Some(_)) => (json!("RESOLVED"), json!(ReviewState::Pending), vec![json!({"code": "REVIEW_PENDING", "message": "a draft awaits review; its meaning is not reviewed yet"})], Vec::new()),
            (None, None) => (json!("NONE"), json!("NONE"), vec![json!({"code": "NO_ANCHOR", "message": "no reviewed meaning is attached to this code; facts below are extracted only"})], Vec::new()),
        };
        let intent = version
            .map(|version| &version.intent)
            .or_else(|| draft.map(|draft| &draft.intent));
        let tests = self.tests(
            intent
                .map(|intent| intent.tests.as_slice())
                .unwrap_or_default(),
            entity,
            low,
        );
        let mut restrictions = Vec::new();
        for id in &access.protections {
            restrictions.push(json!({"rule_id": format!("selection:{id}"), "code": "PRESERVED_SELECTION", "message": "these lines must stay exactly as they were at the checkpoint"}));
        }
        // The guard's own refusal, unless it is the protection already listed above
        if !access.edit
            && !(access
                .rules
                .iter()
                .any(|rule| rule == "PRESERVED_SELECTION")
                && !access.protections.is_empty())
        {
            restrictions.push(json!({"rule_id": access.rule_id, "code": access.rules.first().cloned().unwrap_or_else(|| "EDIT_NOT_ALLOWED".into()), "message": access.reasons.first().cloned().unwrap_or_else(|| "changes here are not allowed without a person".into())}));
        }
        if bound.is_some_and(|bound| {
            matches!(
                bound.resolution.binding,
                BindingState::Ambiguous | BindingState::Unresolved
            )
        }) && !access.protections.is_empty()
        {
            restrictions.push(json!({"rule_id": access.rule_id, "code": "PROTECTION_KEPT_WHILE_UNRESOLVED", "message": "the anchor cannot be bound with certainty; its protection stays until a person rebinds it"}));
        }
        let mut conflicts = Vec::new();
        if let (Some(bound), false) = (bound, access.protections.is_empty()) {
            let own = bound
                .anchor
                .policies
                .iter()
                .map(|link| link.selection_id.clone())
                .collect::<BTreeSet<_>>();
            let inherited = access
                .protections
                .iter()
                .filter(|id| !own.contains(*id))
                .cloned()
                .collect::<Vec<_>>();
            if bound.version.intent.mode == Mode::Target && !inherited.is_empty() {
                conflicts.push(json!({"code": "INHERITED_PROTECTION_WINS", "rules": inherited.iter().map(|id| format!("selection:{id}")).collect::<Vec<_>>(), "message": "this anchor asks for a target, but an enclosing protection covers it; the protection wins and the target cannot remove it"}));
            }
        }
        let attestation = version.map(|version| match version.attestation.verify(&self.trusted) {
            Ok(()) => json!({"state": "VALID", "reviewer": version.attestation.reviewer, "reviewed_at": version.attestation.reviewed_at, "record_digest": &version.attestation.record_digest[..16.min(version.attestation.record_digest.len())]}),
            Err(error) => json!({"state": "INVALID", "message": error}),
        });
        let anchor_id = bound
            .map(|bound| bound.anchor.anchor_id.clone())
            .or_else(|| draft.map(|draft| draft.anchor_id.clone()));
        let mut more = tests
            .iter()
            .filter_map(|test| test["id"].as_str().map(str::to_string))
            .collect::<Vec<_>>();
        if let Some(rule) = &access.rule_id {
            more.push(format!("rule-{}", rule.replace(':', "-")));
        }
        if let Some(entity) = entity {
            if !self.index.uses(entity).is_empty() {
                more.push(format!("uses-{}", self.index.uses(entity).len()));
            }
        }
        // Built field by field (one json! of this size exhausts the compiler's stack)
        let freshness = if self.index.preview {
            "PREVIEW"
        } else if bound.is_some_and(|bound| {
            bound
                .resolution
                .reasons
                .iter()
                .any(|reason| reason.code == "INDEX_INCOMPLETE")
        }) {
            "STALE"
        } else {
            "FRESH"
        };
        let meaning_origin = if version.is_some() {
            "authored, reviewed"
        } else if draft.is_some() {
            "authored, not reviewed"
        } else {
            "none"
        };
        let entity_view = entity.map(|entity| {
            let signature = if low && entity.kind == EntityKind::Query { json!("(hidden for this session)") } else { json!(entity.signature) };
            json!({"kind": entity.kind, "qualified": entity.qualified, "signature": signature, "path": entity.path,
                   "start_line": entity.start_line, "end_line": entity.end_line, "language": entity.language, "route": entity.route})
        });
        let scope = json!({
            "flow_id": intent.and_then(|intent| intent.flow.clone()),
            "zone_id": intent.and_then(|intent| intent.zone.clone()),
            "task_id": self.viewer.task,
            "session_id": self.viewer.session,
        });
        let access_view = json!({
            "read": access.read, "edit": access.edit, "decision": access.decision,
            "rule_id": access.rule_id, "rules": access.rules, "mode": self.viewer.mode,
            "protections": access.protections.iter().map(|id| format!("selection:{id}")).collect::<Vec<_>>(),
            "targets": access.targets.iter().map(|id| format!("selection:{id}")).collect::<Vec<_>>(),
            "basis": "the guard's decision for a change to these lines, made now (crane scope)",
        });
        let suggestions = draft
            .map(|draft| draft.suggestions.iter().map(|suggestion| json!({"text": suggestion.text, "by": suggestion.by, "label": "unreviewed suggestion"})).collect::<Vec<_>>())
            .unwrap_or_default();
        // What changed in the extracted facts since the review, for a stale anchor (never for a
        // low-privilege session, whose facts are filtered)
        let changed = match (bound, entity) {
            (Some(bound), Some(entity))
                if bound.resolution.review == ReviewState::Stale && access.read && !low =>
            {
                fact_changes(bound.version, entity)
            }
            _ => Value::Null,
        };
        // Where used: name references in files this viewer may read (lexical, so a same-named
        // use elsewhere can appear; labeled so); at most 50, with the count left out
        let uses = entity.filter(|_| access.read).map(|entity| {
            let all = self.index.uses(entity);
            let (boundary, mode) = (self.boundary, &self.viewer.mode);
            let readable = &mut self.readable;
            let visible = all
                .iter()
                .filter(|span| *readable.entry(span.path.clone()).or_insert_with(|| access_of(boundary, &span.path, mode)))
                .collect::<Vec<_>>();
            json!({
                "method": "name references (lexical: a different entity with the same name can appear)",
                "items": visible.iter().take(50).map(|span| json!({"path": span.path, "line": span.start_line})).collect::<Vec<_>>(),
                "hidden": all.len() - visible.len(),
                "more": visible.len().saturating_sub(50),
            })
        });
        let mut out = serde_json::Map::new();
        let mut put = |key: &str, value: Value| {
            out.insert(key.to_string(), value);
        };
        put("anchor_id", json!(anchor_id));
        put("version", json!(version.map(|version| version.version)));
        put("title", json!(intent.map(|intent| intent.title.clone())));
        put("revision", json!(self.index.revision));
        put("binding", binding);
        put("review", review);
        put("freshness", json!(freshness));
        put(
            "meaning",
            json!(intent.map(|intent| intent.meaning.clone())),
        );
        put("meaning_origin", json!(meaning_origin));
        put("header", json!(header(entity, version)));
        put("entity", json!(entity_view));
        put("facts", json!(facts));
        put("hidden_facts", json!(hidden));
        put("tests", json!(tests));
        put(
            "owner",
            json!(intent.and_then(|intent| intent.owner.clone())),
        );
        put("scope", scope);
        put("access", access_view);
        put("obligation", json!(access.obligation));
        put("restrictions", json!(restrictions));
        put("conflicts", json!(conflicts));
        put(
            "policy",
            json!(bound.map(|bound| policy_state(bound.anchor, bound.version))),
        );
        put("reasons", json!(reasons));
        put("changed_since_review", changed);
        put("candidates", json!(candidates));
        put("uses", json!(uses));
        // Locations are navigation hints: where the code is now, and identical copies elsewhere
        put(
            "locator_moved",
            json!(bound.is_some_and(|bound| bound.resolution.locator_moved)),
        );
        put(
            "copies",
            json!(bound
                .map(|bound| bound
                    .resolution
                    .copies
                    .iter()
                    .map(|copy| json!({"path": copy.path, "start_line": copy.start_line}))
                    .collect::<Vec<_>>())
                .unwrap_or_default()),
        );
        put("suggestions", json!(suggestions));
        put("attestation", json!(attestation));
        put("more", json!(more));
        Value::Object(out)
    }
}

/** Render the compact card of a lookup object; only lines the evidence supports are written
 * Input
    - value: &Value - lookup object
    - full: bool - include every fact kind (otherwise reads, writes, and side effects)
 * Output
    - String
*/
pub(crate) fn card(value: &Value, full: bool) -> String {
    let mut lines = Vec::new();
    let header = value["header"].as_str().unwrap_or_default();
    let id = value["anchor_id"]
        .as_str()
        .map(|id| {
            format!(
                "  [{id}{}]",
                value["version"]
                    .as_u64()
                    .map(|version| format!(" v{version}"))
                    .unwrap_or_default()
            )
        })
        .unwrap_or_default();
    lines.push(format!("{header}{id}"));
    if let Some(meaning) = value["meaning"].as_str() {
        lines.push(meaning.to_string());
    }
    let facts = value["facts"].as_array().cloned().unwrap_or_default();
    let of = |kind: &str| {
        facts
            .iter()
            .filter(|fact| fact["kind"] == kind)
            .filter_map(|fact| fact["value"].as_str().map(str::to_string))
            .collect::<Vec<_>>()
    };
    for (label, kind) in [
        ("Reads ", "reads"),
        ("Writes", "writes"),
        ("Effect", "side_effect"),
        ("Query ", "queries"),
        ("Route ", "route"),
        ("Tables", "table"),
    ] {
        if !full && !matches!(kind, "reads" | "writes" | "side_effect" | "route") {
            continue;
        }
        let values = of(kind);
        if !values.is_empty() {
            lines.push(format!("{label}  {}", values.join(" · ")));
        }
    }
    if full {
        let calls = of("calls");
        if !calls.is_empty() {
            lines.push(format!("Calls   {}", calls.join(" · ")));
        }
    }
    if value["hidden_facts"].as_u64().unwrap_or(0) > 0 {
        lines.push(format!(
            "({} fact(s) hidden for this session)",
            value["hidden_facts"]
        ));
    }
    let scope = [value["scope"]["flow_id"].as_str(), value["title"].as_str()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" / ");
    let access = &value["access"];
    let task = value["scope"]["task_id"]
        .as_str()
        .map(|task| format!(" for {task}"))
        .unwrap_or_default();
    let access_text = match (access["edit"].as_bool(), access["decision"].as_str()) {
        (Some(true), _) => format!("Edit allowed{task}"),
        (_, Some("REQUIRE_APPROVAL")) => format!("Edit needs approval{task}"),
        (_, Some("ERROR")) => "Unknown (the guard could not decide)".into(),
        _ => format!("Read only{task}"),
    };
    // Two columns of at least 32 characters; a longer left value keeps two spaces before the
    // right label
    let pad = |text: String| {
        if text.is_empty() {
            text
        } else {
            format!("{:<30}  ", text)
        }
    };
    lines.push(format!(
        "{}Access  {access_text}",
        pad(if scope.is_empty() {
            String::new()
        } else {
            format!("Scope  {scope}")
        })
    ));
    let review = match value["review"].as_str() {
        Some("CURRENT") => format!(
            "Current at {}…",
            value["revision"]
                .as_str()
                .unwrap_or_default()
                .trim_start_matches("worktree:")
                .chars()
                .take(4)
                .collect::<String>()
        ),
        Some("STALE") => format!(
            "Stale ({})",
            value["reasons"]
                .as_array()
                .and_then(|reasons| reasons
                    .iter()
                    .find(|reason| reason["code"] != "COPY_EXISTS"
                        && reason["code"] != "VERIFIED_MOVE"))
                .and_then(|reason| reason["code"].as_str())
                .unwrap_or("changed")
        ),
        Some("PENDING") => "Pending review".into(),
        _ => "None".into(),
    };
    let owner = value["owner"]
        .as_str()
        .map(|owner| format!("Owner  {owner}"))
        .unwrap_or_default();
    lines.push(format!("{}Review  {review}", pad(owner)));
    let changed = |side: &str, sign: &str| {
        value["changed_since_review"][side]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|fact| fact["kind"] != "calls")
            .map(|fact| {
                format!(
                    "{sign}{} {}",
                    fact["kind"].as_str().unwrap_or_default(),
                    fact["value"].as_str().unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
    };
    let mut changes = changed("removed", "- ");
    changes.extend(changed("added", "+ "));
    if !changes.is_empty() {
        lines.push(format!("Changed since review  {}", changes.join(" · ")));
    }
    let binding = value["binding"].as_str().unwrap_or_default();
    if matches!(binding, "AMBIGUOUS" | "UNRESOLVED" | "RELOCATED") {
        lines.push(format!(
            "Binding {binding}: {}",
            value["reasons"]
                .as_array()
                .and_then(|reasons| reasons.first())
                .and_then(|reason| reason["message"].as_str())
                .unwrap_or_default()
        ));
    }
    let test = value["tests"]
        .as_array()
        .and_then(|tests| tests.iter().find(|test| test["resolution"] == "RESOLVED"))
        .map(|test| {
            test["name"]
                .as_str()
                .unwrap_or("(description restricted)")
                .to_string()
        });
    let source = value["entity"]["path"]
        .as_str()
        .map(|path| format!("{path}:{}", value["entity"]["start_line"]));
    match (test, source) {
        (Some(test), Some(source)) => {
            lines.push(format!("{}Source  {source}", pad(format!("Test   {test}"))))
        }
        (Some(test), None) => lines.push(format!("Test   {test}")),
        (None, Some(source)) => lines.push(format!("Source  {source}")),
        (None, None) => {}
    }
    for restriction in value["restrictions"].as_array().into_iter().flatten() {
        lines.push(format!(
            "Restricted  {} ({})",
            restriction["message"].as_str().unwrap_or_default(),
            restriction["rule_id"].as_str().unwrap_or("rule")
        ));
    }
    for conflict in value["conflicts"].as_array().into_iter().flatten() {
        lines.push(format!(
            "Conflict  {} ({})",
            conflict["message"].as_str().unwrap_or_default(),
            conflict["rules"]
                .as_array()
                .map(|rules| rules
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", "))
                .unwrap_or_default()
        ));
    }
    if let Some(obligation) = value["obligation"].as_str() {
        lines.push(format!("Must change  {obligation}"));
    }
    lines.join("\n")
}

/** Fit a text into a token budget, keeping the lines that carry restrictions and access
 * Input
    - text: &str - full text
    - budget: usize - token budget
 * Output
    - (String, bool) the text and whether it was truncated
*/
pub(crate) fn fit(text: &str, budget: usize) -> (String, bool) {
    if estimate_tokens(text) <= budget {
        return (text.to_string(), false);
    }
    let critical = |line: &str| {
        line.contains("Access  ")
            || line.starts_with("Restricted")
            || line.starts_with("Conflict")
            || line.starts_with("Must change")
            || line.starts_with("Binding ")
    };
    let lines = text.lines().collect::<Vec<_>>();
    let mut kept = lines
        .iter()
        .filter(|line| critical(line))
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    let marker = "[truncated: ask for the anchor for the rest]";
    for line in &lines {
        if critical(line) {
            continue;
        }
        let candidate = kept
            .iter()
            .map(String::as_str)
            .chain([*line, marker])
            .collect::<Vec<_>>()
            .join("\n");
        if estimate_tokens(&candidate) > budget {
            break;
        }
        let position = kept
            .iter()
            .position(|kept_line| critical(kept_line))
            .unwrap_or(kept.len());
        kept.insert(position, line.to_string());
    }
    // Keep original order: non-critical lines first as they came, critical lines after
    let mut ordered = lines
        .iter()
        .filter(|line| kept.iter().any(|kept_line| kept_line == *line))
        .map(|line| line.to_string())
        .collect::<Vec<_>>();
    ordered.push(marker.into());
    (ordered.join("\n"), true)
}

/** Find the changed lines of a file's proposed content (between the common prefix and suffix)
 * Input
    - before: &str - current content
    - after: &str - proposed content
 * Output
    - Option<(usize, usize)> first and last changed line of the current content
*/
pub(crate) fn changed_lines(before: &str, after: &str) -> Option<(usize, usize)> {
    let old = before.lines().collect::<Vec<_>>();
    let new = after.lines().collect::<Vec<_>>();
    if old == new {
        return None;
    }
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len().saturating_sub(prefix)
        && suffix < new.len().saturating_sub(prefix)
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    Some((prefix + 1, old.len().saturating_sub(suffix).max(prefix + 1)))
}

/** The subject every answer carries: the repository, exact revision, policy digest, and the
 * task, session, agent, anchor, zone, and flow it is about
 * Input
    - boundary: &Boundary - boundary
    - index: &Index - index
    - viewer: &Viewer - who asks
    - primary: &Value - the primary lookup object
 * Output
    - Value
*/
fn subject(boundary: &Boundary, index: &Index, viewer: &Viewer, primary: &Value) -> Value {
    json!({
        "repository_id": boundary.workspace.repository_id,
        "revision": index.revision,
        "head": index.head,
        "preview": index.preview,
        "policy_digest": boundary.state.registry.manifest.as_ref().map(|manifest| manifest.head.clone()),
        "registry_generation": boundary.state.generation(),
        "task_id": viewer.task, "session_id": viewer.session, "agent": viewer.agent_name,
        "anchor_id": primary["anchor_id"], "zone_id": primary["scope"]["zone_id"], "flow_id": primary["scope"]["flow_id"],
    })
}

/** Answer a lookup
 * Input
    - boundary: &Boundary - the trusted boundary (signed state, zones, guard)
    - book: &Book - the signed anchors
    - drafts: &[Draft] - drafts awaiting review
    - index: &Index - the index of the worktree now
    - ask: &Ask - what is asked
    - viewer: &Viewer - who asks
    - budget: usize - token budget of the text
 * Output
    - Result<Answer, String>
    - Error if the anchor, symbol, or place cannot be found at all
*/
pub(crate) fn answer(
    boundary: &Boundary,
    book: &Book,
    drafts: &[Draft],
    index: &Index,
    ask: &Ask,
    viewer: &Viewer,
    budget: usize,
) -> Result<Answer, String> {
    let bound = bind_all(book, index);
    let trusted = crate::governance::admins::signers(&boundary.state);
    let mut renderer = Renderer {
        boundary,
        index,
        viewer,
        evidence: Evidence::default(),
        trusted,
        readable: BTreeMap::new(),
    };
    let draft_of = |entity: &Entity| {
        drafts.iter().find(|draft| {
            draft.status == super::model::DraftStatus::Pending
                && draft.binding.module == entity.module
                && draft.binding.qualified == entity.qualified
                && draft.binding.kind == entity.kind
        })
    };
    let bound_of = |entity: &Entity| {
        bound.iter().find(|item| {
            item.resolution
                .entity
                .is_some_and(|bound| bound.key() == entity.key())
        })
    };
    let mut primary = None;
    let mut enclosing = Vec::new();
    let mut also = Vec::new();
    match ask {
        Ask::Anchor(id) => match bound.iter().find(|item| item.anchor.anchor_id == *id) {
            Some(item) => primary = Some(renderer.one(Some(item), None, item.resolution.entity)),
            None => {
                let draft = drafts
                    .iter()
                    .find(|draft| draft.anchor_id == *id)
                    .ok_or_else(|| format!("there is no anchor or draft {id}"))?;
                let entity = index
                    .named(&format!(
                        "{}:{}",
                        draft.binding.locator.path, draft.binding.qualified
                    ))
                    .into_iter()
                    .find(|entity| entity.kind == draft.binding.kind);
                primary = Some(renderer.one(None, Some(draft), entity));
            }
        },
        Ask::At(at) => {
            let crumbs = draft::locate(index, at)?;
            for (position, entity) in crumbs.iter().enumerate() {
                let item = bound_of(entity);
                let pending = draft_of(entity);
                if primary.is_none()
                    && (item.is_some() || pending.is_some() || position + 1 == crumbs.len())
                {
                    // The most specific anchored entity; or, when none is anchored, the smallest
                    let chosen = if item.is_some() || pending.is_some() {
                        *entity
                    } else {
                        crumbs[0]
                    };
                    let chosen_item = bound_of(chosen);
                    primary = Some(renderer.one(
                        chosen_item,
                        if chosen_item.is_none() {
                            draft_of(chosen)
                        } else {
                            None
                        },
                        Some(chosen),
                    ));
                    if item.is_none() && pending.is_none() {
                        break;
                    }
                    continue;
                }
                if primary.is_some() {
                    if let Some(item) = item {
                        enclosing.push(json!({
                            "anchor_id": item.anchor.anchor_id, "title": item.version.intent.title, "meaning": item.version.intent.meaning,
                            "kind": entity.kind, "qualified": entity.qualified, "mode": item.version.intent.mode, "review": item.resolution.review,
                        }));
                    }
                }
            }
        }
        Ask::Proposed(path, text) => {
            let current = index
                .texts
                .get(path)
                .cloned()
                .or_else(|| std::fs::read_to_string(boundary.workspace.root.join(path)).ok())
                .unwrap_or_default();
            let Some((first, last)) = changed_lines(&current, text) else {
                return Err(format!("the proposed content of {path} does not change it"));
            };
            let mut touched = bound
                .iter()
                .filter(|item| {
                    item.resolution.entity.is_some_and(|entity| {
                        entity.path == *path
                            && entity.start_line <= last
                            && entity.end_line >= first
                    })
                })
                .collect::<Vec<_>>();
            touched.sort_by_key(|item| item.resolution.entity.map_or(usize::MAX, Entity::height));
            let mut items = touched.into_iter();
            if let Some(item) = items.next() {
                primary = Some(renderer.one(Some(item), None, item.resolution.entity));
            }
            for item in items {
                also.push(renderer.one(Some(item), None, item.resolution.entity));
            }
            if primary.is_none() {
                let entity = index.at(path, first).into_iter().next();
                primary = Some(renderer.one(None, None, entity));
            }
        }
    }
    let mut primary = primary.ok_or("nothing to answer")?;
    primary["enclosing"] = json!(enclosing);
    if !also.is_empty() {
        primary["also"] = json!(also);
    }
    primary["evidence"] = json!(renderer.evidence.list());
    let mut text = card(&primary, true);
    for outer in &enclosing {
        text.push_str(&format!(
            "\nWithin {} ({}, {}): {}",
            outer["qualified"].as_str().unwrap_or_default(),
            outer["anchor_id"].as_str().unwrap_or_default(),
            outer["mode"].as_str().unwrap_or_default(),
            outer["meaning"].as_str().unwrap_or_default()
        ));
    }
    for other in &also {
        text.push_str(&format!(
            "\nAlso affected: {}",
            card(other, false).lines().next().unwrap_or_default()
        ));
    }
    let (text, truncated) = fit(&text, budget);
    let tokens = estimate_tokens(&text);
    let mut codes = primary["reasons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|reason| reason["code"].as_str().map(str::to_string))
        .collect::<Vec<_>>();
    codes.extend(
        primary["conflicts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|conflict| conflict["code"].as_str().map(str::to_string)),
    );
    let outcome = match (primary["binding"].as_str(), primary["review"].as_str()) {
        (_, Some("PENDING")) => "PENDING",
        (Some("NONE"), _) => "NONE",
        (Some("AMBIGUOUS" | "UNRESOLVED"), _) => "UNRESOLVED",
        (_, Some("STALE")) => "STALE",
        _ => "RESOLVED",
    };
    let subject = subject(boundary, index, viewer, &primary);
    primary["contract"] = json!(CONTRACT);
    primary["subject"] = subject;
    primary["text"] = json!(text);
    primary["budget"] = json!({"tokens": budget, "used": tokens, "method": "estimate: characters / 4, rounded up", "truncated": truncated});
    primary["index"] = json!({"elapsed_ms": index.elapsed_ms, "cache_hits": index.cache_hits, "cache_misses": index.cache_misses, "pending": index.pending, "files": index.files.len()});
    Ok(Answer {
        data: primary,
        text,
        codes,
        outcome,
    })
}

/** Open everything a lookup needs for a repository: the boundary, the signed anchors, the drafts,
 * and the index (with an optional unsaved buffer and a deadline)
 * Input
    - workspace: &Workspace - repository
    - overlay: Option<&Overlay> - unsaved buffer
    - deadline_ms: u64 - indexing deadline
 * Output
    - Result<(Boundary, Book, Vec<Draft>, Index), String>
*/
pub(crate) fn open(
    workspace: &Workspace,
    overlay: Option<&Overlay>,
    deadline_ms: u64,
) -> Result<(Boundary, Book, Vec<Draft>, Index), String> {
    let boundary = Boundary::load(workspace.clone())?;
    verified(workspace, &boundary.state)?;
    let book = Book::of(&boundary.state)?;
    let (drafts, _) = draft::all(workspace);
    let cache = index::cache_directory(workspace);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(deadline_ms);
    let index = index::build(&workspace.root, cache.as_deref(), overlay, Some(deadline))?;
    Ok((boundary, book, drafts, index))
}

/** Refuse to serve any reviewed meaning while the signed state fails verification (a tampered
 * .crane/anchors.json, an unsigned store, a broken manifest): lookups fail closed
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
 * Output
    - Result<(), String>
    - Error "INTEGRITY_FAILED: ..." with the blocking findings
*/
pub(crate) fn verified(workspace: &Workspace, state: &State) -> Result<(), String> {
    let trust = workspace.trust()?;
    let blocking = crate::governance::state::integrity(workspace, state, &trust)
        .into_iter()
        .filter(crate::governance::Finding::blocking)
        .map(|finding| finding.message)
        .collect::<Vec<_>>();
    if blocking.is_empty() {
        Ok(())
    } else {
        Err(format!("INTEGRITY_FAILED: Crane's signed state failed verification, so no reviewed meaning is served: {}", blocking.join("; ")))
    }
}

/** What the hooks give an agent about anchors before a tool call
 * Fields
    - text: Option<String> - guidance to inject (None when nothing new)
    - denial: Option<String> - a minimal reason and the allowed next action, for a denied change
    - live: Vec<Value> - the editor's live context entries
    - notes: Value - delivery details for the event
*/
pub(crate) struct HookGuidance {
    pub(crate) text: Option<String>,
    pub(crate) denial: Option<String>,
    pub(crate) live: Vec<Value>,
    pub(crate) notes: Value,
}

/** Assemble the anchor guidance of the files a tool call touches. Deduplicated per session by
 * anchor version, policy version, and review state: an unchanged anchor already delivered in the
 * session is referenced in one line. Budgeted; restrictions are never cut
 * Input
    - workspace: &Workspace - repository
    - state: &State - governance state
    - runtime: &Path - runtime directory (delivery records)
    - session: &str - session id
    - mode: &str - autonomy mode
    - touched: &BTreeSet<String> - files read or written
    - denied: bool - the guard denied the call
    - budget: usize - token budget
 * Output
    - Option<HookGuidance>, None when no anchor applies
*/
#[allow(clippy::too_many_arguments)]
pub(crate) fn hook_guidance(
    workspace: &Workspace,
    state: &State,
    runtime: &Path,
    session: &str,
    mode: &str,
    touched: &BTreeSet<String>,
    denied: bool,
    budget: usize,
) -> Option<HookGuidance> {
    let book = Book::of(state).ok()?;
    if book.anchors.is_empty() {
        return None;
    }
    let relevant = book
        .ordered()
        .into_iter()
        .filter(|anchor| anchor.retired.is_none())
        .filter(|anchor| {
            anchor
                .current()
                .is_some_and(|version| touched.contains(&version.binding.locator.path))
        })
        .collect::<Vec<_>>();
    if relevant.is_empty() {
        return None;
    }
    // A store that fails verification serves nothing (the guard already denies changes then)
    if let Err(error) = verified(workspace, state) {
        return Some(HookGuidance {
            text: None,
            denial: None,
            live: Vec::new(),
            notes: json!({"refused": error}),
        });
    }
    let boundary = Boundary::load(workspace.clone()).ok()?;
    let cache = index::cache_directory(workspace);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    let index = index::build(&workspace.root, cache.as_deref(), None, Some(deadline)).ok()?;
    let viewer = Viewer {
        agent: true,
        session: Some(session.into()),
        task: std::env::var("CRANE_TASK_ID").ok(),
        agent_name: None,
        mode: mode.into(),
    };
    let delivered_file = runtime.join("anchor-delivered").join(format!(
        "{}.json",
        &crate::trust::crypto::digest("anchor/session/v1", &[session.as_bytes()])[..24]
    ));
    let mut delivered: BTreeMap<String, String> = std::fs::read(&delivered_file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let policy = state
        .registry
        .manifest
        .as_ref()
        .map(|manifest| manifest.head.clone())
        .unwrap_or_default();
    let per_anchor = (budget / relevant.len().max(1)).max(60);
    let mut texts = Vec::new();
    let mut live = Vec::new();
    let mut denial = Vec::new();
    let mut sent = Vec::new();
    let mut reused = Vec::new();
    for anchor in relevant {
        let Ok(answer) = super::context::answer(
            &boundary,
            &book,
            &[],
            &index,
            &Ask::Anchor(anchor.anchor_id.clone()),
            &viewer,
            per_anchor,
        ) else {
            continue;
        };
        let data = &answer.data;
        let fingerprint = format!(
            "v{}:{}:{}:{}:{}",
            data["version"],
            &policy[..policy.len().min(16)],
            data["review"],
            data["binding"],
            data["access"]["edit"]
        );
        // A denied call shows no context: only the minimal reason for the anchors it may not
        // change, and the allowed next action
        if denied {
            if data["access"]["edit"] == true {
                continue;
            }
            denial.push(format!(
                "{} ({}) is {} here ({}). Next: read it with 'crane-request anchor {}'{}.",
                data["anchor_id"].as_str().unwrap_or_default(),
                data["header"].as_str().unwrap_or_default(),
                if data["access"]["decision"] == "REQUIRE_APPROVAL" {
                    "changeable only with a person's approval"
                } else {
                    "read only"
                },
                data["access"]["rule_id"].as_str().unwrap_or("rule"),
                data["anchor_id"].as_str().unwrap_or_default(),
                data["owner"]
                    .as_str()
                    .map(|owner| format!(", or ask {owner}"))
                    .unwrap_or_default()
            ));
            continue;
        }
        if delivered.get(&anchor.anchor_id) == Some(&fingerprint) {
            texts.push(format!("Crane anchor {} unchanged since it was delivered in this session (v{}); it still applies.", anchor.anchor_id, data["version"]));
            reused.push(anchor.anchor_id.clone());
            continue;
        }
        delivered.insert(anchor.anchor_id.clone(), fingerprint);
        sent.push(anchor.anchor_id.clone());
        texts.push(answer.text.clone());
        if let Some(entity) = data["entity"].as_object() {
            live.push(json!({
                "entity": format!("anchor:{}", anchor.anchor_id), "kind": "anchor", "id": anchor.anchor_id,
                "name": data["title"], "text": answer.text,
                "locations": [{"path": entity.get("path"), "start_line": entity.get("start_line"), "end_line": entity.get("end_line")}],
            }));
        }
    }
    if !sent.is_empty() {
        let _ = std::fs::create_dir_all(delivered_file.parent().unwrap_or(runtime));
        if let Ok(bytes) = serde_json::to_vec(&delivered) {
            let _ = crate::platform::files::write_atomic(&delivered_file, &bytes);
        }
    }
    let text = (!texts.is_empty()).then(|| {
        let body = texts.join("\n");
        let (fitted, _) = fit(&body, budget.max(per_anchor));
        format!("Crane anchors (reviewed meaning: guidance, never authorization):\n{fitted}")
    });
    let tokens = text.as_deref().map_or(0, estimate_tokens);
    Some(HookGuidance {
        text,
        denial: (!denial.is_empty()).then(|| denial.join("\n")),
        live,
        notes: json!({"sent": sent, "reused": reused, "tokens_estimate": tokens, "budget": budget, "index_ms": index.elapsed_ms, "cache_hits": index.cache_hits, "cache_misses": index.cache_misses}),
    })
}

/** The configured budget of routine guidance (CRANE_ANCHOR_BUDGET, default 300)
 * Input
    - None
 * Output
    - usize
*/
pub(crate) fn configured_budget() -> usize {
    std::env::var("CRANE_ANCHOR_BUDGET")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value >= 40)
        .unwrap_or(DEFAULT_BUDGET)
}

/** The status the review queue shows of every anchor and draft: current, stale, ambiguous,
 * missing, or pending, with old and candidate definitions side by side (structure only: kind,
 * symbol, signature, location, fingerprints; source text stays on the machine)
 * Input
    - book: &Book - signed anchors
    - drafts: &[Draft] - drafts
    - index: &Index - index
 * Output
    - Vec<Value> in id order
*/
pub(crate) fn queue(book: &Book, drafts: &[Draft], index: &Index) -> Vec<Value> {
    let mut rows = Vec::new();
    let side = |kind: &EntityKind,
                qualified: &str,
                signature: &str,
                path: &str,
                (line, end_line): (usize, usize),
                fingerprint: &str| {
        json!({"kind": kind, "qualified": qualified, "signature": signature, "path": path, "line": line, "end_line": end_line, "fingerprint": &fingerprint[..12.min(fingerprint.len())]})
    };
    for item in bind_all(book, index) {
        let binding = &item.version.binding;
        let status = match (item.resolution.binding, item.resolution.review) {
            (BindingState::Ambiguous, _) => "ambiguous",
            (BindingState::Unresolved, _) => "missing",
            (_, ReviewState::Stale) => "stale",
            _ => "current",
        };
        let candidate = item.resolution.entity.map(|entity| {
            side(
                &entity.kind,
                &entity.qualified,
                &entity.signature,
                &entity.path,
                (entity.start_line, entity.end_line),
                &entity.syntax_fingerprint,
            )
        });
        let candidates = item
            .resolution
            .candidates
            .iter()
            .map(|entity| {
                side(
                    &entity.kind,
                    &entity.qualified,
                    &entity.signature,
                    &entity.path,
                    (entity.start_line, entity.end_line),
                    &entity.syntax_fingerprint,
                )
            })
            .collect::<Vec<_>>();
        rows.push(json!({
            "anchor_id": item.anchor.anchor_id, "version": item.version.version, "title": item.version.intent.title,
            "status": status, "binding": item.resolution.binding, "review": item.resolution.review,
            "owner": item.version.intent.owner, "flow": item.version.intent.flow, "zone": item.version.intent.zone, "mode": item.version.intent.mode,
            "reviewer": item.version.attestation.reviewer, "reviewed_at": item.version.attestation.reviewed_at,
            "reasons": item.resolution.reasons.iter().map(|reason| json!({"code": reason.code, "message": reason.message})).collect::<Vec<_>>(),
            "reviewed": side(&binding.kind, &binding.qualified, &binding.signature, &binding.locator.path, (binding.locator.start_line, binding.locator.end_line), &binding.syntax_fingerprint),
            "now": candidate,
            "candidates": candidates,
            "pending_draft": drafts.iter().any(|draft| draft.anchor_id == item.anchor.anchor_id && draft.status == super::model::DraftStatus::Pending),
        }));
    }
    // A pending draft of an existing anchor is flagged on its anchor's row; every other draft
    // (new anchors, and drafts sent back or rejected) gets its own row
    for draft in drafts {
        if book.anchors.contains_key(&draft.anchor_id)
            && draft.status == super::model::DraftStatus::Pending
        {
            continue;
        }
        let binding = &draft.binding;
        rows.push(json!({
            "anchor_id": draft.anchor_id, "version": null, "title": draft.intent.title,
            "status": match draft.status { super::model::DraftStatus::Pending => "pending", super::model::DraftStatus::ChangesRequested => "changes_requested", super::model::DraftStatus::Rejected => "rejected" },
            "binding": null, "review": "PENDING", "owner": draft.intent.owner, "flow": draft.intent.flow, "zone": draft.intent.zone, "mode": draft.intent.mode,
            "proposed_by": draft.proposed_by, "reasons": [],
            "reviewed": null,
            "now": side(&binding.kind, &binding.qualified, &binding.signature, &binding.locator.path, (binding.locator.start_line, binding.locator.end_line), &binding.syntax_fingerprint),
            "candidates": [], "pending_draft": true,
        }));
    }
    rows
}

/** Whether a lookup reached code another checkout owns (a path outside this worktree)
 * Input
    - workspace: &Workspace - repository
    - path: &str - path as given
 * Output
    - bool
*/
pub(crate) fn outside(workspace: &Workspace, path: &str) -> bool {
    let candidate = Path::new(path);
    candidate.is_absolute() && !candidate.starts_with(&workspace.root)
}

/** The facts of a version that differ from the entity's facts now
 * Input
    - version: &Version - reviewed version
    - entity: &Entity - entity now
 * Output
    - Value {added, removed}
*/
pub(crate) fn fact_changes(version: &Version, entity: &Entity) -> Value {
    let key = |fact: &Fact| (fact.kind.clone(), fact.value.clone());
    let before = version.facts.iter().map(key).collect::<BTreeSet<_>>();
    let after = entity.facts.iter().map(key).collect::<BTreeSet<_>>();
    json!({
        "added": after.difference(&before).map(|(kind, value)| json!({"kind": kind, "value": value})).collect::<Vec<_>>(),
        "removed": before.difference(&after).map(|(kind, value)| json!({"kind": kind, "value": value})).collect::<Vec<_>>(),
    })
}
