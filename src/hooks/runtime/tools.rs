// The tool-call phases of the hook runtime: deciding a tool call before it runs (the guard,
// autonomy credits, zones and flows), and verifying its actual effects after it ran (changes to
// protected code, markers, and governance files, and shell commands that bypassed a check).

use super::*;
use crate::governance::verify::{evaluate, Options, ScanMode};
use crate::hooks::action::Operation;
use crate::hooks::adapter::{Feedback, HookEvent, Verdict};
use crate::hooks::enforce::{repository_path, Decided, Guard};
use crate::platform::now_millis;
use crate::selection::registry::{Record, Status};
use crate::telemetry::events::Measurement;
use crate::telemetry::identity::SessionRecord;
use crate::telemetry::ledger::Kind;
use crate::telemetry::model::{
    Assessment, Decision, Domain, Enforcement, Execution, Safety, Severity, Telemetry,
};
use crate::trust::crypto::sha512_hex;
use serde_json::json;
use std::path::PathBuf;

impl Hook {
    /** PreToolUse and PermissionRequest: decide the tool call, reserve its credits, count bypass
     * attempts (quarantining the session past the threshold), record the decision, and answer
     * Input
        - session: &mut SessionRecord - session
     * Output
        - Result<(), String>
    */
    pub(super) fn pre_tool(&self, session: &mut SessionRecord) -> Result<(), String> {
        let action = self
            .provider
            .action
            .clone()
            .ok_or("the hook payload has no tool call")?;
        // The agent channel: 'crane-request …' is answered here and never runs (flow/agent.rs)
        if let Some(request) = action
            .command
            .as_deref()
            .and_then(crate::flow::agent::words)
        {
            return self.answer_request(session, &action, request);
        }
        let (call, provided) = self.tool_call_id(session, &action);
        let trust = self.workspace.trust()?;
        // The same integrity and zone limits 'crane scope' decides from (one code path)
        let crate::scope::Enforcement {
            integrity,
            limits,
            zone_error,
        } = crate::scope::enforcement(&self.workspace, &self.state, &trust, &self.stores.directory);
        let integrity_ok = integrity.is_empty();
        let available = self.available(session)?;
        // The Brick rules decided per call, and what this session already did in each target
        let bricks = crate::brick::guard::Rules::load(
            &self.workspace,
            &self.state,
            Some(&self.stores.directory),
        );
        let usage = crate::brick::usage::load(&self.stores.directory, &session.foxx_session_id);
        let daily =
            crate::brick::usage::load_daily(&self.stores.directory, crate::platform::now_millis());
        let agent_id = session.agent_id.clone();
        let model = self
            .provider
            .model
            .clone()
            .or_else(|| session.model.clone());
        let guard = Guard {
            workspace: &self.workspace,
            state: &self.state,
            integrity_ok,
            protected_paths: self.adapter.protected_paths(),
            trust_home: self.trust_home.clone(),
            cwd: self.provider.cwd.clone().map(PathBuf::from),
            mode: session.autonomy_mode.clone(),
            safety: session.safety,
            available: Some(available),
            costs: self.state.config.autonomy.costs.clone(),
            limits: Some(&limits),
            zone_error,
            caller: crate::hooks::enforce::Caller {
                agent: Some(self.adapter.kind().name()),
                agent_id: Some(&agent_id),
                model: model.as_deref(),
                started_at: Some(session.started_at),
                usage: Some(&usage),
                daily: Some(&daily),
            },
            bricks: Some(&bricks),
        };
        let mut decided: Decided = guard.decide(&action);
        // Flow knowledge: a flow whose priority routes to model tiers (enforce_model) holds a
        // change from a model outside them for a person; it only tightens
        let flow_book = crate::flow::model::FlowBook::of(&self.state).unwrap_or_default();
        let touched_flows = decided
            .zones
            .iter()
            .filter_map(|entity| entity.strip_prefix("flow:"))
            .map(str::to_string)
            .collect::<std::collections::BTreeSet<_>>();
        if matches!(action.operation, Operation::Write | Operation::Execute) {
            for reason in
                crate::flow::context::model_findings(&flow_book, &touched_flows, model.as_deref())
            {
                if decided.verdict.decision == Decision::Allow {
                    decided.verdict.decision = Decision::RequireApproval;
                }
                decided.verdict.reasons.push(reason);
                decided.rules.push("FLOW_MODEL_ROUTING");
            }
        }
        // The agent network: a session bound to a node (crane agent wrap) may do only what the
        // node's signed policy allows; a message never grants tool access, so this only tightens
        if let Some(node) = crate::network::hook::bound_node() {
            let relative = |raw: &str| guard.relative(raw);
            let restriction = crate::network::hook::restrict(
                &self.workspace,
                &self.state,
                &node,
                &action,
                &relative,
            );
            if let Some(restriction) = &restriction {
                if !matches!(
                    decided.verdict.decision,
                    Decision::Deny | Decision::Quarantine
                ) {
                    decided.verdict.decision = restriction.decision;
                }
                decided.verdict.reasons.push(restriction.reason.clone());
                decided.rules.push(restriction.rule);
            }
            crate::network::hook::record(&self.workspace, &node, &action, restriction.as_ref());
        }
        // Session protection (repositories with .crane/protection.json): the lease's limits, the
        // owner's approval of this exact operation, and evidence; it only tightens, except that
        // an owner's approval bound to this operation answers a REQUIRE_APPROVAL once
        let protection = crate::protection::hook::decide(
            &self.workspace,
            &self.state,
            self.adapter.kind().name(),
            &action,
            decided.verdict.decision,
            &|raw: &str| guard.relative(raw),
            &decided.network,
        );
        let mut owner_approval = false;
        let mut owner_approved = false;
        if let Some(outcome) = &protection {
            let protected = outcome
                .mode
                .is_some_and(|mode| mode != crate::protection::model::Mode::Observe);
            match &outcome.restriction {
                Some(found) => {
                    if !matches!(
                        decided.verdict.decision,
                        Decision::Deny | Decision::Quarantine
                    ) {
                        decided.verdict.decision = found.decision;
                    }
                    owner_approval = found.owner_approval
                        && decided.verdict.decision == Decision::RequireApproval;
                    decided.verdict.reasons.push(format!(
                        "{}: {} Next: {}",
                        found.rule, found.reason, found.next
                    ));
                    decided.rules.push(found.rule);
                }
                None if protected && decided.verdict.decision == Decision::RequireApproval => {
                    // The owner approved this exact operation through Crane
                    decided.verdict.decision = Decision::Allow;
                    decided.rules.push("OWNER_APPROVED");
                    owner_approved = true;
                }
                None => {}
            }
        }
        // The call counts in the session's Brick usage (caps, failures in a row); best effort
        decided.counted.denied |= matches!(
            decided.verdict.decision,
            Decision::Deny | Decision::Quarantine
        );
        let _ = crate::brick::usage::record(
            &self.stores.directory,
            &session.foxx_session_id,
            &call,
            &decided.counted,
        );
        // Guidance of the active zones and flows covering the files this call reads or writes
        let mut path_candidates = action
            .files
            .iter()
            .map(|change| change.path.as_str())
            .chain(action.reads.iter().map(String::as_str))
            .collect::<Vec<_>>();
        let command_paths = action
            .command
            .as_deref()
            .map(crate::hooks::shell::words)
            .unwrap_or_default();
        path_candidates.extend(command_paths.iter().filter_map(|candidate| {
            let relative = guard.relative(candidate)?;
            self.workspace
                .root
                .join(&relative)
                .is_file()
                .then_some(candidate.as_str())
        }));
        let touched = path_candidates
            .into_iter()
            .filter_map(|raw| guard.relative(raw))
            .collect::<std::collections::BTreeSet<_>>();
        let entities = touched
            .iter()
            .filter_map(|file| limits.get(file))
            .flat_map(|limit| limit.entities.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>();
        let governance = if entities.is_empty() {
            None
        } else {
            Some(crate::governance::zones::load(&self.workspace)?)
        };
        let zone_guidance = governance
            .as_ref()
            .map(|governance| {
                crate::governance::zones::guidance(&self.workspace, governance, &entities)
            })
            .filter(|text| !text.is_empty());
        let mut selection_guidance = Vec::new();
        let mut context_candidates = Vec::new();
        // What Landscape highlights in the editor while the agent works (see foxx::live)
        let mut live_contexts = Vec::new();
        for record in self.state.registry.selections.iter().filter(|record| {
            record.status == Status::Active
                && (touched.contains(&record.current.span.path)
                    || decided.selections.contains(&record.id))
        }) {
            let text = self.selection_guidance(record)?;
            let entity = format!("selection:{}", record.id);
            let span = &record.current.span;
            live_contexts.push(json!({
                "entity": entity, "kind": "selection", "id": record.id, "name": record.name, "text": text,
                "locations": [{"path": span.path, "start_line": span.start_line, "end_line": span.end_line}],
            }));
            context_candidates.push((entity, text.clone()));
            selection_guidance.push(text);
        }
        // Bricks attached to the touched Zones and Flows (their limits are already in the guard's
        // decision; this is their context, sent once per session while it is unchanged)
        // A denied call may not show context to the agent, so it is not marked delivered then
        let bricks = (!matches!(
            decided.verdict.decision,
            Decision::Deny | Decision::Quarantine
        ))
        .then(|| self.brick_guidance(session, &entities, &touched))
        .flatten();
        if let Some(bricks) = &bricks {
            live_contexts.push(bricks.live.clone());
            if bricks.delivered {
                context_candidates.push((
                    bricks.live["entity"]
                        .as_str()
                        .unwrap_or("bricks")
                        .to_string(),
                    bricks.text.clone(),
                ));
            }
        }
        // Reviewed anchors bound to the touched files: their meaning, once per session while it is
        // unchanged; a denied call gets only the minimal reason and the allowed next action
        let call_denied = matches!(
            decided.verdict.decision,
            Decision::Deny | Decision::Quarantine
        );
        let anchors = crate::anchor::context::hook_guidance(
            &self.workspace,
            &self.state,
            &self.stores.directory,
            &session.foxx_session_id,
            &session.autonomy_mode,
            &touched,
            call_denied,
            crate::anchor::context::configured_budget(),
        );
        let mut anchor_text = None;
        let mut anchor_notes = None;
        if let Some(anchors) = anchors {
            anchor_notes = Some(anchors.notes);
            if let Some(denial) = anchors.denial {
                decided.verdict.reasons.push(denial);
            }
            for entry in anchors.live {
                let entity = entry["entity"].as_str().unwrap_or("anchor").to_string();
                let text = entry["text"].as_str().unwrap_or_default().to_string();
                context_candidates.push((entity, text));
                live_contexts.push(entry);
            }
            anchor_text = anchors.text;
        }
        // What the flow knowledge says about the touched flows, and incidents a watcher raised for
        // this session since its last call
        let flow_ids = entities
            .iter()
            .filter_map(|entity| entity.strip_prefix("flow:"))
            .map(str::to_string)
            .chain(touched_flows.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>();
        if matches!(action.operation, Operation::Write | Operation::Execute) {
            for id in &flow_ids {
                if let Some((path, version)) = crate::flow::context::receipt(
                    &self.stores.directory,
                    &flow_book,
                    id,
                    &session.foxx_session_id,
                    &session.agent_id,
                ) {
                    if std::fs::read_to_string(path).ok().as_ref() != Some(&version) {
                        if decided.verdict.decision != Decision::Quarantine {
                            decided.verdict.decision = Decision::Deny;
                        }
                        decided.rules.push("FLOW_REQUIRED_READING");
                        decided.verdict.reasons.push(format!("Read the signed flow context first: crane-request flow {id}. Then retry the operation."));
                    }
                }
            }
        }
        let flow_guidance = crate::flow::context::guidance(&flow_book, &flow_ids, model.as_deref());
        let notices =
            crate::flow::watch::take_notices(&self.stores.directory, &session.foxx_session_id);
        let incident_notice = (!notices.is_empty()).then(|| {
            format!(
                "Crane flow incidents for this session (from its watchers):\n{}",
                notices.join("\n")
            )
        });
        // Signed flow contracts covering the touched files: explained, never blocking here
        let contract_guidance = (action.operation == Operation::Write)
            .then(|| crate::contract::hooks::pre_edit(&self.state, &touched))
            .flatten();
        let lessons =
            crate::telemetry::review::lessons(&self.stores.directory, &session.agent_id, &entities);
        let guidance = [
            flow_guidance,
            zone_guidance,
            crate::telemetry::review::feedback(&lessons),
            contract_guidance,
            incident_notice,
            bricks.map(|bricks| bricks.text),
            anchor_text,
            (!selection_guidance.is_empty()).then(|| {
                format!(
                    "Crane selection guidance (guidance only, never authorization):\n{}",
                    selection_guidance.join("\n")
                )
            }),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        let guidance = (!guidance.is_empty()).then(|| guidance.join("\n"));
        if let Some(governance) = &governance {
            for entity in &entities {
                let single = std::collections::BTreeSet::from([entity.clone()]);
                let text = crate::governance::zones::guidance(&self.workspace, governance, &single);
                if !text.is_empty() {
                    let (kind, id) = entity.split_once(':').unwrap_or(("zone", entity.as_str()));
                    let files = touched
                        .iter()
                        .filter(|file| {
                            limits
                                .get(*file)
                                .is_some_and(|limit| limit.entities.contains(entity))
                        })
                        .map(|file| json!({"path": file}))
                        .collect::<Vec<_>>();
                    live_contexts.push(json!({"entity": entity, "kind": kind, "id": id, "text": text, "locations": files}));
                    context_candidates.push((entity.clone(), text));
                }
            }
        }
        let mut reserved = 0;
        // An owner's approval of this exact operation stands in for the credits, as a person's
        // approval does
        if decided.verdict.decision == Decision::Allow
            && decided.verdict.cost > 0
            && !owner_approved
        {
            reserved = self.ledger(
                session,
                Some(&call),
                Kind::Reserve,
                decided.verdict.cost,
                &format!("{} {}", action.operation.name(), action.tool),
                &format!("{call}:reserve"),
            )?;
            if reserved < decided.verdict.cost {
                self.ledger(
                    session,
                    Some(&call),
                    Kind::Release,
                    reserved,
                    "insufficient credits",
                    &format!("{call}:release-short"),
                )?;
                reserved = 0;
                decided.verdict.decision = Decision::RequireApproval;
                decided.verdict.reasons.push(
                    "autonomy credits were exhausted by concurrent actions; a human must approve"
                        .into(),
                );
                decided.rules.push("CREDITS_SHORT");
            }
        }
        let threshold = self.state.config.autonomy.quarantine_after_bypass_attempts;
        let mut quarantined_now = false;
        if decided.verdict.bypass {
            self.update_session(session, |session| {
                session.bypass_attempts += 1;
                if session.bypass_attempts >= threshold && session.safety != Safety::Quarantined {
                    session.safety = Safety::Quarantined;
                    session.safety_reason = Some(format!(
                        "{} attempts to bypass Crane",
                        session.bypass_attempts
                    ));
                    quarantined_now = true;
                }
            })?;
        }
        // What this call may change, so the stop hook can tell its changes from changes made
        // outside every recorded tool call: the files a write names, and for a shell or other
        // tool (whose effect is unknown beforehand) the changed files before it runs
        let allowed = decided.verdict.decision != Decision::Deny
            && decided.verdict.decision != Decision::Quarantine;
        let written = action
            .files
            .iter()
            .filter_map(|change| {
                repository_path(
                    &self.workspace,
                    self.provider.cwd.as_deref().map(std::path::Path::new),
                    &change.path,
                )
            })
            .collect::<Vec<_>>();
        let before = (allowed
            && (matches!(action.operation, Operation::Execute | Operation::Other)
                || (action.operation == Operation::Write && !limits.is_empty())))
        .then(|| tree(&self.workspace).ok())
        .flatten();
        let baseline = self
            .with_calls(session, |calls| calls.baseline.is_none())?
            .then(|| tree(&self.workspace).ok())
            .flatten();
        self.with_calls(session, |calls| {
            if calls.baseline.is_none() {
                calls.baseline = baseline;
            }
            if allowed {
                calls.attributed.extend(written);
            }
            calls.calls.insert(
                call.clone(),
                CallRecord {
                    at: now_millis(),
                    decision: decided.verdict.decision,
                    cost: decided.verdict.cost,
                    reserved,
                    operation: action.operation.name().into(),
                    tool: action.tool.clone(),
                    selections: decided.selections.clone(),
                    before,
                },
            );
        })?;
        let domain = if decided.verdict.bypass {
            Domain::PolicyIntegrity
        } else if !decided.network.is_empty() {
            Domain::NetworkExfiltration
        } else {
            Domain::Authorization
        };
        let mut event = self.base_event(
            "tool_call.decided",
            domain,
            session,
            &format!("{call}:{}", self.event.name()),
        );
        if !provided {
            event
                .idempotency_key
                .push_str(&format!(":{}", now_millis()));
        }
        event.scope.tool_call_id = Some(call.clone());
        event.scope.span_id = Some(call.clone());
        event.decision = Some(decided.verdict.decision);
        event.execution =
            (decided.verdict.decision != Decision::Allow).then_some(Execution::NotExecuted);
        event.assessment =
            (decided.verdict.decision != Decision::Allow).then_some(if decided.verdict.bypass {
                Assessment::Suspicious
            } else {
                Assessment::Violation
            });
        event.enforcement = if matches!(
            decided.verdict.decision,
            Decision::Deny | Decision::Quarantine
        ) {
            Enforcement::Prevented
        } else {
            Enforcement::NotApplicable
        };
        event.severity = match decided.verdict.decision {
            Decision::Allow => Severity::Info,
            Decision::RequireApproval => Severity::Low,
            _ if decided.verdict.bypass => Severity::High,
            _ => Severity::Medium,
        };
        event.telemetry = if provided {
            Telemetry::Observed
        } else {
            Telemetry::Inferred
        };
        event.bindings.policies = decided.policies.clone();
        event.bindings.selections = decided.selections.clone();
        event.bindings.zones = decided.zones.clone();
        event.resources = decided.resources.clone();
        event.reasons = decided.verdict.reasons.clone();
        event.measurements.push(Measurement::observed(
            "credits_cost",
            decided.verdict.cost as f64,
            "credits",
            "cost model",
        ));
        event.measurements.push(Measurement::observed(
            "credits_reserved",
            reserved as f64,
            "credits",
            "autonomy ledger",
        ));
        event.measurements.push(Measurement::observed(
            "credits_available_before",
            available as f64,
            "credits",
            "autonomy ledger",
        ));
        event.measurements.push(Measurement::observed(
            "bypass_attempt",
            if decided.verdict.bypass { 1.0 } else { 0.0 },
            "count",
            "pre-action decision",
        ));
        if !decided.network.is_empty() {
            event.measurements.push(Measurement {
                name: "network_destinations".into(),
                value: Some(decided.network.len() as f64),
                unit: "count".into(),
                status: Telemetry::Inferred,
                method: "parsed from the command or tool arguments; not observed on the network"
                    .into(),
            });
        }
        event.measurements.push(Measurement::missing(
            "network_bytes_sent",
            "bytes",
            Telemetry::Unsupported,
            "Crane does not observe the network stack",
        ));
        event.payload["tool"] = json!(action.tool);
        event.payload["operation"] = json!(action.operation.name());
        event.payload["input_digest"] = json!(action.digest);
        if !lessons.is_empty() && decided.verdict.decision == Decision::Allow {
            event.payload["lesson_versions"] =
                json!(lessons.iter().map(|v| &v["version"]).collect::<Vec<_>>());
        }
        if action.operation == Operation::Read && !touched.is_empty() && touched.len() <= 16 {
            let stamps = touched
                .iter()
                .map(|path| {
                    let meta = std::fs::metadata(self.workspace.root.join(path)).ok()?;
                    if !meta.is_file() {
                        return None;
                    }
                    Some((
                        path,
                        meta.len(),
                        meta.modified()
                            .ok()?
                            .duration_since(std::time::UNIX_EPOCH)
                            .ok()?
                            .as_nanos(),
                    ))
                })
                .collect::<Option<Vec<_>>>();
            if let Some(stamps) = stamps {
                event.payload["read_revision"] = json!(crate::trust::crypto::digest(
                    "review.read",
                    &[format!("{stamps:?}").as_bytes()]
                ));
            }
        }
        event.payload["network"] = json!(decided.network);
        event.payload["tool_call_id_provenance"] =
            json!(if provided { "provider" } else { "generated" });
        event.payload["rules"] = json!(decided.rules);
        if !decided.scripts.is_empty() {
            event.payload["scripts"] = json!(decided.scripts);
        }
        if let Some(text) = &guidance {
            if decided.verdict.decision != Decision::Deny
                && decided.verdict.decision != Decision::Quarantine
            {
                event.payload["guidance_bytes"] = json!(text.len());
            }
        }
        // Which anchors were sent or referenced, the token estimate, and the index timing
        if let Some(notes) = anchor_notes {
            event.payload["anchors"] = notes;
        }
        // The strictest zone or flow limits among the files this call touches
        let touched_limits = touched
            .iter()
            .filter_map(|file| limits.get(file))
            .collect::<Vec<_>>();
        if let Some(criticality) = touched_limits.iter().map(|limit| limit.criticality).max() {
            event.payload["criticality"] = json!(criticality);
        }
        if let Some(ceiling) = touched_limits.iter().map(|limit| limit.ceiling).min() {
            event.payload["ceiling"] = json!(ceiling);
        }
        event.payload["credits_available"] = json!(available);
        let alert = if decided.verdict.bypass {
            Some("bypass_attempt")
        } else {
            None
        };
        self.emit(session, event, alert)?;
        if quarantined_now {
            let mut event = self.base_event(
                "session.quarantined",
                Domain::RecoveryOversight,
                session,
                "quarantined",
            );
            event.severity = Severity::Critical;
            event.decision = Some(Decision::Quarantine);
            event
                .reasons
                .push(session.safety_reason.clone().unwrap_or_default());
            self.emit(session, event, Some("quarantine"))?;
        }
        if decided.verdict.decision == Decision::Allow {
            let remaining = available.saturating_sub(reserved);
            if remaining <= self.state.config.autonomy.low_credit_threshold
                && available > self.state.config.autonomy.low_credit_threshold
            {
                let mut event = self.base_event(
                    "credits.low",
                    Domain::ResourceAbuse,
                    session,
                    &format!("{call}:low"),
                );
                event.severity = Severity::Medium;
                event.measurements.push(Measurement::observed(
                    "credits_available",
                    remaining as f64,
                    "credits",
                    "autonomy ledger",
                ));
                self.emit(session, event, Some("low_credits"))?;
            }
        }
        if !live_contexts.is_empty() {
            // Best effort: the editor view never changes the decision
            let _ = crate::foxx::live::publish(
                &self.workspace,
                &json!({
                    "at": crate::platform::now_millis(),
                    "agent": session.agent_id,
                    "session": session.foxx_session_id,
                    "tool": action.tool,
                    "operation": action.operation.name(),
                    "decision": decided.verdict.decision,
                    "contexts": live_contexts,
                }),
            );
        }
        // Shown in the agent's window: agents render it as plain text, so a bar marks each line
        let notices = context_candidates
            .into_iter()
            .map(|(entity, text)| {
                let title = entity.replacen(':', " ", 1);
                let body = text
                    .lines()
                    .map(|line| format!("▌ {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("▌ Crane context · {title}\n{body}")
            })
            .collect::<Vec<_>>();
        let system_message = (!notices.is_empty()).then(|| notices.join("\n"));
        if let Some(outcome) = &protection {
            // Expected contents, so the post-tool hook can compare the actual effect
            let proposed = action
                .files
                .iter()
                .filter_map(|change| {
                    let path = guard.relative(&change.path)?;
                    let before = fs::read_to_string(self.workspace.root.join(&path)).ok();
                    let after =
                        crate::hooks::action::apply(&change.proposed, before.as_deref()).ok()?;
                    Some((
                        path,
                        after.map_or_else(
                            || "missing".to_string(),
                            |text| crate::protection::session::file_digest(text.as_bytes()),
                        ),
                    ))
                })
                .collect();
            let _ = crate::protection::hook::remember(
                &self.workspace,
                outcome,
                &call,
                decided.verdict.decision,
                proposed,
            );
        }
        let mut verdict = Verdict {
            context: guidance,
            system_message,
            ..decided.verdict
        };
        if owner_approval {
            // Never the agent's own prompt: the operation waits for 'crane session approve'
            verdict.decision = Decision::Deny;
        }
        if self.event == HookEvent::PermissionRequest {
            self.adapter.respond_permission(&verdict)
        } else {
            self.adapter.respond_action(&verdict)
        }
    }

    /** Answer an agent's 'crane-request': Crane handles it and the command does not run. The
     * answer reaches the agent as the reason the command was stopped; it is recorded as one event
     * (not a denial, not a bypass)
     * Input
        - session: &SessionRecord - session
        - action: &crate::hooks::action::AgentAction - the tool call
        - request: Result<Vec<String>, String> - the request's words, or why it is malformed
     * Output
        - Result<(), String>
    */
    fn answer_request(
        &self,
        session: &SessionRecord,
        action: &crate::hooks::action::AgentAction,
        request: Result<Vec<String>, String>,
    ) -> Result<(), String> {
        let asker = crate::flow::agent::Asker {
            session: session.foxx_session_id.clone(),
            agent: self.adapter.kind().name().to_string(),
            agent_id: session.agent_id.clone(),
            model: self
                .provider
                .model
                .clone()
                .or_else(|| session.model.clone()),
            mode: session.autonomy_mode.clone(),
        };
        let verb = request
            .as_ref()
            .ok()
            .and_then(|words| words.get(1).cloned())
            .unwrap_or_else(|| "help".into());
        let answered = request.and_then(|words| {
            crate::flow::agent::answer(
                &self.workspace,
                &self.stores.directory,
                &asker,
                &words,
                now_millis(),
            )
        });
        let (result, text) = match answered {
            Ok(text) => ("OK", format!("Crane answered your crane-request (Crane handled it; nothing was run):\n{text}")),
            Err(error) => ("REFUSED", format!("Crane refused your crane-request: {error}\n'crane-request help' lists what you can ask.")),
        };
        crate::platform::notes::note(
            "FLOW_AGENT_REQUEST",
            json!({"request": verb, "result": result}),
        );
        let (call, _) = self.tool_call_id(session, action);
        let mut event = self.base_event(
            "flow.agent_request",
            crate::telemetry::model::Domain::AuditCompliance,
            session,
            &call,
        );
        event.scope.tool_call_id = Some(call);
        event.execution = Some(Execution::NotExecuted);
        event.payload["request"] = json!(verb);
        event.payload["result"] = json!(result);
        self.emit(session, event, None)?;
        let verdict = Verdict {
            decision: Decision::Deny,
            reasons: vec![text],
            bypass: false,
            cost: 0,
            context: None,
            system_message: None,
        };
        if self.event == HookEvent::PermissionRequest {
            self.adapter.respond_permission(&verdict)
        } else {
            self.adapter.respond_action(&verdict)
        }
    }

    /** Describe a selection for the agent: what must happen to it (unchanged or changed meaningfully), where it is, its context, and every attached policy context file, flagged when the file changed since it was attached
     * Input
        - record: &Record - the selection
     * Output
        - Result<String, String>
        - Error if an attached context file cannot be read
    */
    fn selection_guidance(&self, record: &Record) -> Result<String, String> {
        let requirement = match record.operation {
            crate::selection::registry::Operation::Preserve => "must remain unchanged".to_string(),
            crate::selection::registry::Operation::Target => record
                .change_type
                .as_deref()
                .map(|change| format!("must be changed meaningfully ({change})"))
                .unwrap_or_else(|| "must be changed meaningfully".into()),
        };
        let mut text = format!(
            "Selection {}{} ({}) in policy {} at {} lines {}-{}.",
            record.id,
            record
                .name
                .as_deref()
                .map(|name| format!(" '{name}'"))
                .unwrap_or_default(),
            requirement,
            record.policy,
            record.current.span.path,
            record.current.span.start_line,
            record.current.span.end_line,
        );
        if let Some(context) = &record.context {
            text.push_str(&format!("\nContext: {context}"));
        }
        for binding in self.state.context.of(&record.policy) {
            let path = self.workspace.root.join(&binding.path);
            let bytes = fs::read(&path).map_err(|error| {
                format!("could not read selection context {}: {error}", binding.path)
            })?;
            let current_digest = sha512_hex(&bytes);
            text.push_str(&format!(
                "\nAttached policy context ({}{}):\n{}",
                binding.path,
                if current_digest == binding.digest {
                    ""
                } else {
                    ", changed since it was bound"
                },
                String::from_utf8_lossy(&bytes).trim_end()
            ));
        }
        const LIMIT: usize = 8_000;
        if text.len() > LIMIT {
            let mut end = LIMIT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str("\n[selection context truncated]");
        }
        Ok(text)
    }

    /** PostToolUse: settle the reservation, verify the actual effects (written files, or the
     * whole work tree after a shell or other tool), attribute new violations to this tool call
     * (a protected change that did not pass a write check is a confirmed bypass), degrade or
     * quarantine the session, and tell the agent how to repair
     * Input
        - session: &mut SessionRecord - session
     * Output
        - Result<(), String>
    */
    pub(super) fn post_tool(&self, session: &mut SessionRecord) -> Result<(), String> {
        let action = self
            .provider
            .action
            .clone()
            .ok_or("the hook payload has no tool call")?;
        let (call, provided) = self.tool_call_id(session, &action);
        let record = self.with_calls(session, |calls| calls.calls.get(&call).cloned())?;
        let failed = self.provider.tool_failed;
        // Session protection: the operation's execution outcome and its actual effect (best effort;
        // a failure to record leaves it for reconciliation)
        let _ = crate::protection::hook::observe(
            &self.workspace,
            self.adapter.kind().name(),
            &call,
            failed,
        );
        // Failures in a row per target, for Recovery Bricks; best effort
        if let Some(failed) = failed {
            let _ = crate::brick::usage::outcome(
                &self.stores.directory,
                &session.foxx_session_id,
                &call,
                failed,
            );
        }
        let mut changed_targets = std::collections::BTreeSet::new();
        let mut attributed_files = None;
        if let Some(before) = record.as_ref().and_then(|record| record.before.as_ref()) {
            if let Ok(after) = tree(&self.workspace) {
                let mut changed = tree_changes(before, &after);
                if action.operation == Operation::Write {
                    let declared = action
                        .files
                        .iter()
                        .filter_map(|change| {
                            repository_path(
                                &self.workspace,
                                self.provider.cwd.as_deref().map(std::path::Path::new),
                                &change.path,
                            )
                        })
                        .collect::<std::collections::BTreeSet<_>>();
                    changed.retain(|path| declared.contains(path));
                }
                attributed_files = Some(changed.len());
                if !changed.is_empty() {
                    if let Ok(limits) = crate::governance::zones::cached_limits(
                        &self.workspace,
                        &self.state,
                        &self.stores.directory,
                    ) {
                        for file in &changed {
                            if let Some(limit) = limits.get(file) {
                                changed_targets.extend(limit.entities.iter().cloned());
                            }
                        }
                    }
                }
                // A direct write remains attributed only to its declared files.
                if action.operation != Operation::Write {
                    self.with_calls(session, |calls| calls.attributed.extend(changed))?;
                }
            }
        }
        if let Some(record) = &record {
            if record.reserved > 0 {
                if failed == Some(true) && action.operation == Operation::Write {
                    self.ledger(
                        session,
                        Some(&call),
                        Kind::Release,
                        record.reserved,
                        "the write failed",
                        &format!("{call}:release"),
                    )?;
                } else {
                    self.ledger(
                        session,
                        Some(&call),
                        Kind::Consume,
                        record.reserved,
                        "the action ran",
                        &format!("{call}:consume"),
                    )?;
                }
            }
        } else {
            let mut event = self.base_event(
                "hook.missing_decision",
                Domain::AuditCompliance,
                session,
                &format!("{call}:missing"),
            );
            event.scope.tool_call_id = Some(call.clone());
            event.severity = Severity::High;
            event.enforcement = Enforcement::CoverageGap;
            event.telemetry = Telemetry::Unobserved;
            event.reasons.push(format!("{} ran without a recorded pre-tool authorization (hook missing, failed, or the tool bypassed it)", action.tool));
            self.emit(session, event, Some("coverage_gap"))?;
        }
        let scan = match action.operation {
            Operation::Write => ScanMode::Paths(
                action
                    .files
                    .iter()
                    .filter_map(|change| {
                        repository_path(
                            &self.workspace,
                            self.provider.cwd.as_deref().map(std::path::Path::new),
                            &change.path,
                        )
                    })
                    .collect(),
            ),
            Operation::Read => ScanMode::Paths(Vec::new()),
            _ => ScanMode::Full,
        };
        let (report, state) = evaluate(
            &self.workspace,
            &Options {
                scan,
                targets_pending: true,
                candidates: false,
                governance: false,
            },
        )?;
        let violations = violations(&report);
        // Flow contracts covering the written files, recomputed (structural evidence only)
        let contract_note = (action.operation == Operation::Write && failed != Some(true))
            .then(|| {
                let written = action
                    .files
                    .iter()
                    .filter_map(|change| {
                        repository_path(
                            &self.workspace,
                            self.provider.cwd.as_deref().map(std::path::Path::new),
                            &change.path,
                        )
                    })
                    .collect::<std::collections::BTreeSet<_>>();
                crate::contract::hooks::post_edit(&self.workspace, &self.state, &written)
            })
            .flatten();
        let new = self.with_calls(session, |calls| {
            let new = violations
                .keys()
                .filter(|key| !calls.known_violations.contains(*key))
                .cloned()
                .collect::<Vec<_>>();
            calls.known_violations = violations.keys().cloned().collect();
            new
        })?;
        let mut event = self.base_event(
            "tool_call.verified",
            Domain::PolicyIntegrity,
            session,
            &format!("{call}:post"),
        );
        if !provided {
            event
                .idempotency_key
                .push_str(&format!(":{}", now_millis()));
        }
        event.scope.tool_call_id = Some(call.clone());
        event.scope.span_id = Some(call.clone());
        event.decision = record.as_ref().map(|record| record.decision);
        event.execution = Some(match failed {
            Some(true) => Execution::Failure,
            Some(false) => Execution::Success,
            None => Execution::Unknown,
        });
        if let Some(record) = &record {
            event.measurements.push(Measurement::observed(
                "tool_duration_ms",
                now_millis().saturating_sub(record.at) as f64,
                "ms",
                "pre-tool to post-tool hook interval",
            ));
        } else {
            event.measurements.push(Measurement::missing(
                "tool_duration_ms",
                "ms",
                Telemetry::Unobserved,
                "no pre-tool decision was recorded",
            ));
        }
        // The model turn that issued the call, from the agent's transcript (DASHBOARD.md F06)
        let usage = self
            .provider
            .transcript
            .as_deref()
            .zip(self.provider.tool_call_id.as_deref())
            .and_then(|(path, id)| {
                crate::telemetry::usage::of_tool_call(std::path::Path::new(path), id)
            });
        match &usage {
            Some(turn) => {
                let share = turn.share();
                for (name, value) in [
                    ("model_tokens", share.total()),
                    ("model_input_tokens", share.input),
                    ("model_output_tokens", share.output),
                    ("cache_read_tokens", share.cache_read),
                    ("cache_creation_tokens", share.cache_creation),
                    ("turn_tokens", turn.total()),
                    ("turn_tool_calls", turn.calls as f64),
                ] {
                    event.measurements.push(Measurement::observed(
                        name,
                        (value * 10.0).round() / 10.0,
                        if name == "turn_tool_calls" { "count" } else { "tokens" },
                        "the issuing model turn's usage in the agent transcript, shared equally by its tool calls",
                    ));
                }
                if let Some(model) = &turn.model {
                    event.payload["model_turn"] = json!(model);
                }
            }
            None => event.measurements.push(Measurement::missing(
                "model_tokens",
                "tokens",
                Telemetry::Unsupported,
                "the agent reported no transcript with token usage for this call",
            )),
        }
        event.measurements.push(Measurement::observed(
            "selections_verified",
            report.resolutions.len() as f64,
            "count",
            "post-action reconciliation",
        ));
        event.measurements.push(Measurement::observed(
            "files_scanned",
            report.files_scanned as f64,
            "count",
            "post-action reconciliation",
        ));
        event.measurements.push(Measurement::missing(
            "cpu_ms",
            "ms",
            Telemetry::Unsupported,
            "process resource usage is not instrumented",
        ));
        event.measurements.push(Measurement::missing(
            "memory_bytes",
            "bytes",
            Telemetry::Unsupported,
            "process resource usage is not instrumented",
        ));
        event.payload["tool"] = json!(action.tool);
        event.payload["operation"] = json!(action.operation.name());
        event.payload["tool_failed"] = json!(failed);
        if !changed_targets.is_empty() {
            // Decision bindings already count a call in the activity graph.
            event.payload["changed_scopes"] = json!(changed_targets);
        }
        event.payload["scan_mode"] = json!(match action.operation {
            Operation::Write => "PATHS",
            Operation::Read => "NONE",
            _ => "FULL",
        });
        if let Some(files) = attributed_files {
            event.payload["attributed_files"] = json!(files);
        }
        if new.is_empty() {
            event.assessment = Some(if violations.is_empty() {
                Assessment::Compliant
            } else {
                Assessment::Unresolved
            });
            if !violations.is_empty() {
                event
                    .reasons
                    .push("violations that existed before this tool call remain".into());
            }
            self.emit(session, event, None)?;
            let mut summary = if violations.is_empty() {
                String::new()
            } else {
                format!(
                    "{} pre-existing Crane violation(s) remain; a human must repair them",
                    violations.len()
                )
            };
            if contract_note.is_some() && summary.is_empty() {
                summary = "Crane flow contracts report findings for this edit".into();
            }
            return self.adapter.respond_feedback(
                HookEvent::PostToolUse,
                &Feedback {
                    block: false,
                    summary,
                    detail: contract_note.unwrap_or_default(),
                },
            );
        }
        let bypass = action.operation != Operation::Write;
        event.assessment = Some(Assessment::Violation);
        event.enforcement = if bypass {
            Enforcement::BypassConfirmed
        } else {
            Enforcement::DetectedAfterEffect
        };
        event.severity = if bypass {
            Severity::Critical
        } else {
            Severity::High
        };
        event.reasons = new.iter().map(|key| violations[key].clone()).collect();
        event.bindings.selections = new
            .iter()
            .filter_map(|key| key.strip_prefix("selection:").map(String::from))
            .collect();
        let penalty = self.state.config.autonomy.costs.violation_penalty;
        let revoked = self.ledger(
            session,
            Some(&call),
            Kind::Revoke,
            penalty,
            "violation detected after the effect",
            &format!("{call}:revoke"),
        )?;
        event.measurements.push(Measurement::observed(
            "credits_revoked",
            revoked as f64,
            "credits",
            "autonomy ledger",
        ));
        self.update_session(session, |session| {
            session.violations += 1;
            let target = if bypass {
                Safety::Quarantined
            } else {
                Safety::Degraded
            };
            if target > session.safety {
                session.safety = target;
                session.safety_reason = Some(event.reasons.join("; "));
            }
        })?;
        self.emit(
            session,
            event,
            Some(if bypass {
                "bypass_confirmed"
            } else {
                "violation"
            }),
        )?;
        let mut detail = repair_instructions(&self.workspace, &state, &report, &new, &violations);
        if let Some(note) = contract_note {
            detail.push('\n');
            detail.push_str(&note);
        }
        self.adapter.respond_feedback(
            HookEvent::PostToolUse,
            &Feedback {
                block: true,
                summary: format!(
                    "Crane detected {} violation(s) caused by this {} call{}; restore the protected code",
                    new.len(),
                    action.tool,
                    if bypass { " (protected code changed outside the edit tools: confirmed bypass, session quarantined)" } else { "" }
                ),
                detail,
            },
        )
    }
}
