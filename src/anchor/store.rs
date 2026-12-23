// Changing the reviewed anchors. Every change is one signed generation through
// governance::state::commit, so only a person with an admin key of the repository can make it, on
// a state that verifies:
//
//   approve         - a draft's meaning becomes a new immutable version. Refused when the code
//                     changed since the draft was made (a stale approval), when the evidence digest
//                     the reviewer saw differs, when the draft came from an unsaved buffer, or when
//                     another version was approved in the meantime. The attestation is signed with
//                     the repository signer and binds reviewer, time, text, evidence, and scope.
//   approve_policy  - separately, a protect or target the version asks for is made through the
//                     existing selection path (crane protect / crane target) and linked
//   reject, request - a reviewer's decision on a draft, recorded in the draft (nothing is signed)
//   retire          - the anchor stops guiding; its history stays
//
// Agents can make drafts and suggestions through their hooks but can never reach these functions:
// each starts with require_human, and the CLI refuses every governance command inside an agent
// session.

use serde_json::json;

use super::draft;
use super::index::Index;
use super::model::{
    binding_digest, evidence_digest, scope_digest, Anchor, Attestation, Book, Draft, DraftStatus,
    Mode, Note, PolicyLink, Purpose, Version,
};
use super::resolve::{resolve, BindingState, ReviewState};
use crate::governance::state::State;
use crate::governance::workspace::Workspace;
use crate::platform::{actor, now_millis};
use crate::trust::require_human;

/** The audit action of anchor changes */
pub(crate) const ANCHORS_CHANGED: &str = "anchors.changed";

/** Check that a draft can be approved now: pending, saved (not a preview), its code unchanged
 * since it was drafted, and the evidence the reviewer saw (when given) the evidence it holds
 * Input
    - draft: &Draft - draft
    - index: &Index - index now
    - expect_evidence: Option<&str> - the evidence digest the reviewer approved
 * Output
    - Result<(), String> with a reason code first
*/
pub(crate) fn approvable(
    draft: &Draft,
    index: &Index,
    expect_evidence: Option<&str>,
) -> Result<(), String> {
    if draft.status != DraftStatus::Pending {
        return Err(format!("DRAFT_NOT_PENDING: draft {} is {:?}; edit it again ('crane anchor add') before approving", draft.anchor_id, draft.status));
    }
    if draft.preview || index.preview {
        return Err("PREVIEW_NOT_SIGNABLE: the draft was made from an unsaved editor buffer; save the file and draft again".into());
    }
    let evidence = evidence_digest(&draft.binding, &draft.facts);
    if let Some(expected) = expect_evidence {
        if !evidence.starts_with(expected) || expected.len() < 8 {
            return Err(format!("EVIDENCE_MISMATCH: the draft's evidence is {}, not the {expected} you reviewed; show it again", &evidence[..16]));
        }
    }
    let resolution = resolve(&draft.binding, &super::model::Carry::defaults(), index);
    if !matches!(
        resolution.binding,
        BindingState::Resolved | BindingState::Relocated
    ) || resolution.review != ReviewState::Current
    {
        let reasons = resolution
            .reasons
            .iter()
            .map(|reason| reason.code)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("STALE_DRAFT: the code changed since draft {} was made ({reasons}); draft it again so the reviewed evidence matches the code", draft.anchor_id));
    }
    Ok(())
}

/** Approve a draft's meaning as a new signed version
 * Input
    - workspace: &Workspace - repository
    - id: &str - anchor id
    - reason: &str - why (audited)
    - expect_evidence: Option<&str> - evidence digest prefix the reviewer saw
    - index: &Index - index now
 * Output
    - Result<(State, Version), String>
*/
pub(crate) fn approve(
    workspace: &Workspace,
    id: &str,
    reason: &str,
    expect_evidence: Option<&str>,
    index: &Index,
) -> Result<(State, Version), String> {
    require_human("crane anchor review")?;
    let draft = draft::load(workspace, id)?
        .ok_or_else(|| format!("there is no draft of {id}; make one with 'crane anchor add'"))?;
    approvable(&draft, index, expect_evidence)?;
    let identity = workspace.trust()?.require_signing_key()?;
    let reviewer = actor();
    if draft.proposed_by == reviewer && draft.proposed_by.starts_with("agent:") {
        return Err(
            "SELF_APPROVAL: an agent's suggestion cannot be approved by the same agent".into(),
        );
    }
    let mut approved = None;
    let state = crate::governance::state::commit(
        workspace,
        "crane anchor review",
        ANCHORS_CHANGED,
        json!({"anchor": id, "change": "approve", "purpose": draft.purpose, "reason": reason, "qualified": draft.binding.qualified}),
        |state, _| {
            let mut book = Book::of(state)?;
            let existing = book.anchors.get(id);
            let current = existing
                .and_then(Anchor::current)
                .map(|version| version.version);
            if current != draft.base_version {
                return Err(format!("CONFLICT: {id} is at version {current:?} but the draft was made for {:?}; draft it again", draft.base_version));
            }
            if draft.purpose == Purpose::Create && existing.is_some() {
                return Err(format!("CONFLICT: {id} already exists"));
            }
            let number = current.unwrap_or(0) + 1;
            let mut attestation = Attestation {
                anchor_id: id.into(),
                version: number,
                reviewer: reviewer.clone(),
                reviewer_key: String::new(),
                reviewed_at: now_millis(),
                approved_text: draft.intent.meaning.clone(),
                evidence_digest: evidence_digest(&draft.binding, &draft.facts),
                scope_digest: scope_digest(&draft.intent, &draft.carry),
                binding_digest: binding_digest(&draft.binding),
                record_digest: String::new(),
                signature: String::new(),
            };
            attestation.seal(&identity);
            let version = Version {
                version: number,
                change: match draft.purpose {
                    Purpose::Create => "created",
                    Purpose::Update => "updated",
                    Purpose::Rebind => "rebound",
                }
                .into(),
                reason: reason.into(),
                binding: draft.binding.clone(),
                intent: draft.intent.clone(),
                facts: draft.facts.clone(),
                suggestions: draft.suggestions.clone(),
                carry: draft.carry.clone(),
                proposed_by: draft.proposed_by.clone(),
                attestation,
            };
            let anchor = book
                .anchors
                .entry(id.to_string())
                .or_insert_with(|| Anchor {
                    anchor_id: id.into(),
                    created_at: now_millis(),
                    versions: Vec::new(),
                    policies: Vec::new(),
                    retired: None,
                });
            anchor.versions.push(version.clone());
            let number = super::model::id_number(id).0;
            if number != u64::MAX {
                book.next_id = book.next_id.max(number + 1);
            }
            state.anchors = Some(book.value());
            approved = Some(version);
            Ok(())
        },
    )?;
    draft::remove(workspace, id)?;
    let version = approved.ok_or("the approval was not applied")?;
    Ok((state, version))
}

/** Approve, separately from the meaning, the protect or target an anchor's current version asks
 * for: the selection is made through the existing path (crane protect / crane target) over the
 * entity's lines now, with the meaning as its context, and linked to the anchor
 * Input
    - workspace: &Workspace - repository
    - id: &str - anchor id
    - reason: &str - why
    - index: &Index - index now
    - policy: Option<String> - policy name (default policy otherwise)
 * Output
    - Result<(State, PolicyLink), String>
*/
pub(crate) fn approve_policy(
    workspace: &Workspace,
    id: &str,
    reason: &str,
    index: &Index,
    policy: Option<String>,
) -> Result<(State, PolicyLink), String> {
    require_human("crane anchor review")?;
    let state = State::load(workspace)?;
    let book = Book::of(&state)?;
    let anchor = book
        .anchors
        .get(id)
        .ok_or_else(|| format!("there is no reviewed anchor {id}; approve its meaning first"))?;
    let version = anchor.current().ok_or("the anchor has no version")?;
    let mode = version.intent.mode;
    if mode == Mode::Guidance {
        return Err(format!(
            "NO_POLICY_REQUESTED: {id} v{} is guidance only; nothing to approve",
            version.version
        ));
    }
    if anchor
        .policies
        .iter()
        .any(|link| link.version == version.version && link.mode == mode)
    {
        return Err(format!(
            "ALREADY_APPROVED: the {} of {id} v{} is already in force",
            mode.name(),
            version.version
        ));
    }
    let resolution = resolve(&version.binding, &version.carry, index);
    let entity = match (resolution.binding, resolution.review, resolution.entity) {
        (BindingState::Resolved | BindingState::Relocated, ReviewState::Current, Some(entity)) => {
            entity
        }
        _ => {
            return Err(format!(
                "STALE_ANCHOR: {id} is {:?}/{:?}; review it again before changing policy",
                resolution.binding, resolution.review
            ))
        }
    };
    // A target may not be placed inside a protection this anchor does not own: the inherited
    // protection wins, and a nested target would otherwise open an exception in it
    if mode == Mode::Target {
        let own = anchor
            .policies
            .iter()
            .map(|link| link.selection_id.as_str())
            .collect::<Vec<_>>();
        if let Some(record) = state.registry.selections.iter().find(|record| {
            record.operation == crate::selection::registry::Operation::Preserve
                && record.status == crate::selection::registry::Status::Active
                && !own.contains(&record.id.as_str())
                && record.current.span.path == entity.path
                && record.current.span.start_line <= entity.end_line
                && record.current.span.end_line >= entity.start_line
        }) {
            return Err(format!("INHERITED_PROTECTION_WINS: {} lines {}-{} are preserved by selection {}; a target cannot remove an inherited protection (remove or narrow that protection first)", entity.path, record.current.span.start_line, record.current.span.end_line, record.id));
        }
    }
    let change_type = match (mode, &version.intent.change_type) {
        (Mode::Target, Some(kind)) => Some(crate::governance::changes::ChangeType::parse(kind)?),
        (Mode::Target, None) => Some(crate::governance::changes::ChangeType::parse("logical_bn")?),
        _ => None,
    };
    let record = crate::selection::create::create(&crate::selection::create::Request {
        operation: if mode == Mode::Protect {
            crate::selection::registry::Operation::Preserve
        } else {
            crate::selection::registry::Operation::Target
        },
        file: entity.path.clone(),
        policy,
        checkpoint: None,
        start_line: Some(entity.start_line),
        end_line: Some(entity.end_line),
        name: None,
        context: Some(format!(
            "{} (anchor {id} v{})",
            version.intent.meaning, version.version
        )),
        change_type,
    })?;
    let link = PolicyLink {
        version: version.version,
        mode,
        selection_id: record.id.clone(),
        approved_by: actor(),
        approved_at: now_millis(),
        reason: reason.into(),
    };
    let stored = link.clone();
    let state = crate::governance::state::commit(
        workspace,
        "crane anchor review",
        ANCHORS_CHANGED,
        json!({"anchor": id, "change": "approve_policy", "mode": mode, "selection": record.id, "reason": reason}),
        |state, _| {
            let mut book = Book::of(state)?;
            let anchor = book.anchors.get_mut(id).ok_or("the anchor disappeared")?;
            anchor.policies.push(stored);
            state.anchors = Some(book.value());
            Ok(())
        },
    )?;
    Ok((state, link))
}

/** Record a reviewer's rejection or request for changes on a draft (nothing is signed)
 * Input
    - workspace: &Workspace - repository
    - id: &str - anchor id
    - reject: bool - reject (true) or request changes (false)
    - reason: &str - why
 * Output
    - Result<Draft, String>
*/
pub(crate) fn decide_draft(
    workspace: &Workspace,
    id: &str,
    reject: bool,
    reason: &str,
) -> Result<Draft, String> {
    require_human("crane anchor review")?;
    let mut draft =
        draft::load(workspace, id)?.ok_or_else(|| format!("there is no draft of {id}"))?;
    draft.status = if reject {
        DraftStatus::Rejected
    } else {
        DraftStatus::ChangesRequested
    };
    draft.notes.push(Note {
        by: actor(),
        at: now_millis(),
        decision: if reject { "reject" } else { "request_changes" }.into(),
        reason: reason.into(),
    });
    draft::save(workspace, &draft)?;
    Ok(draft)
}

/** Retire an anchor: it stops guiding agents; its versions stay
 * Input
    - workspace: &Workspace - repository
    - id: &str - anchor id
    - reason: &str - why
 * Output
    - Result<State, String>
*/
pub(crate) fn retire(workspace: &Workspace, id: &str, reason: &str) -> Result<State, String> {
    require_human("crane anchor retire")?;
    crate::governance::state::commit(
        workspace,
        "crane anchor retire",
        ANCHORS_CHANGED,
        json!({"anchor": id, "change": "retire", "reason": reason}),
        |state, _| {
            let mut book = Book::of(state)?;
            let anchor = book
                .anchors
                .get_mut(id)
                .ok_or_else(|| format!("there is no anchor {id}"))?;
            anchor.retired = Some(json!({"at": now_millis(), "by": actor(), "reason": reason}));
            state.anchors = Some(book.value());
            Ok(())
        },
    )
}
