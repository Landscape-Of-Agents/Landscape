// Binding resolution: where a reviewed anchor's code is now, and whether its review still holds.
// It never reassigns an anchor by name or similarity. The rules, in order:
//
//   1. The same kind, qualified name, overload, and file: the entity is the anchor's (RESOLVED).
//      Its review stays CURRENT only if the signature, the syntax fingerprint, the enclosing scope,
//      and every linked dependency are unchanged, and any difference in layout is one the reviewer
//      allowed to carry (formatting, a line shift). Otherwise it is STALE, with the reasons.
//   2. Not in its file any more: exactly one entity elsewhere with the same kind, qualified name,
//      signature, and syntax fingerprint is a verified move (RELOCATED). The review carries only if
//      the reviewer allowed file moves; otherwise it is STALE until reviewed again.
//      Several such entities (a copy) leave it AMBIGUOUS: protection stays, nobody is chosen.
//   3. Otherwise it is UNRESOLVED. Entities with the same body under another name (a rename) or
//      the same name with another body (a rewrite, a split) are listed as rebind candidates for a
//      person, never chosen.

use serde::Serialize;

use super::extract::Entity;
use super::index::Index;
use super::model::{Binding, Carry};

/** Where an anchor's code is now
 * Variants
    - Resolved - found where it was bound
    - Relocated - found elsewhere by a verified move
    - Ambiguous - several identical candidates; none chosen
    - Unresolved - not found; candidates may be offered for a rebind
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum BindingState {
    Resolved,
    Relocated,
    Ambiguous,
    Unresolved,
}

/** Whether a reviewed meaning still holds
 * Variants
    - Current - the code is equivalent to what was reviewed, under the carry rule
    - Stale - the code changed beyond the carry rule; review again
    - Pending - only a draft exists; nothing is reviewed yet
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum ReviewState {
    Current,
    Stale,
    Pending,
}

/** A reason with a stable code
 * Fields
    - code: &'static str - reason code
    - message: String - plain-language explanation
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Reason {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

/** The result of resolving a binding
 * Fields
    - binding: BindingState - where the code is
    - review: ReviewState - whether the review holds
    - entity: Option<&'a Entity> - the bound entity (Resolved or Relocated)
    - candidates: Vec<&'a Entity> - rebind candidates (Ambiguous or Unresolved)
    - copies: Vec<&'a Entity> - identical entities elsewhere while bound (reported only)
    - reasons: Vec<Reason> - why, in order
    - locator_moved: bool - the entity is no longer at the recorded lines (navigation only)
*/
#[derive(Debug, Clone)]
pub(crate) struct Resolution<'a> {
    pub(crate) binding: BindingState,
    pub(crate) review: ReviewState,
    pub(crate) entity: Option<&'a Entity>,
    pub(crate) candidates: Vec<&'a Entity>,
    pub(crate) copies: Vec<&'a Entity>,
    pub(crate) reasons: Vec<Reason>,
    pub(crate) locator_moved: bool,
}

/** Build a reason
 * Input
    - code: &'static str - code
    - message: impl Into<String> - message
 * Output
    - Reason
*/
pub(crate) fn reason(code: &'static str, message: impl Into<String>) -> Reason {
    Reason {
        code,
        message: message.into(),
    }
}

/** Check a bound entity against what was reviewed, adding the reasons its review is stale
 * Input
    - binding: &Binding - reviewed binding
    - carry: &[Carry] - carry rule
    - entity: &Entity - entity now
    - index: &Index - index (for linked dependencies)
    - moved_file: bool - the entity was found in another file
    - reasons: &mut Vec<Reason> - output
 * Output
    - bool the locator moved
*/
fn compare(
    binding: &Binding,
    carry: &[Carry],
    entity: &Entity,
    index: &Index,
    moved_file: bool,
    reasons: &mut Vec<Reason>,
) -> bool {
    if entity.signature != binding.signature || entity.overloads != binding.overloads {
        reasons.push(reason(
            "SIGNATURE_CHANGED",
            format!(
                "the signature changed from '{}' to '{}'",
                binding.signature, entity.signature
            ),
        ));
    }
    if entity.syntax_fingerprint != binding.syntax_fingerprint {
        reasons.push(reason("BODY_CHANGED", "the code changed since the review (its syntax fingerprint differs), so the reviewed meaning may no longer hold"));
    } else if entity.source_digest != binding.source_digest && !carry.contains(&Carry::Format) {
        reasons.push(reason("FORMAT_NOT_CARRIED", "only the formatting changed, but the reviewer did not allow formatting changes to keep the review"));
    }
    if entity.enclosing != binding.enclosing {
        reasons.push(reason(
            "SCOPE_CHANGED",
            format!(
                "the enclosing scope changed from {:?} to {:?}",
                binding.enclosing, entity.enclosing
            ),
        ));
    }
    if entity.analyzer != binding.analyzer {
        reasons.push(reason(
            "ANALYZER_CHANGED",
            format!(
                "the entity was reviewed with {} and is read with {} now; review it again",
                binding.analyzer, entity.analyzer
            ),
        ));
    }
    for linked in &binding.linked {
        let found = index
            .entities
            .iter()
            .filter(|candidate| {
                candidate.kind == linked.kind && candidate.qualified == linked.qualified
            })
            .collect::<Vec<_>>();
        let same_file = found
            .iter()
            .find(|candidate| candidate.path == linked.path)
            .copied();
        match same_file.or(if found.len() == 1 {
            Some(found[0])
        } else {
            None
        }) {
            Some(candidate) if candidate.syntax_fingerprint == linked.syntax_fingerprint => {}
            Some(_) => reasons.push(reason(
                "DEPENDENCY_CHANGED",
                format!(
                    "{} changed, and the reviewed meaning depends on it",
                    linked.qualified
                ),
            )),
            None => reasons.push(reason(
                "DEPENDENCY_MISSING",
                format!(
                    "{} is no longer found, and the reviewed meaning depends on it",
                    linked.qualified
                ),
            )),
        }
    }
    let moved = entity.path != binding.locator.path
        || entity.start_line != binding.locator.start_line
        || entity.end_line != binding.locator.end_line;
    if moved && !moved_file && !carry.contains(&Carry::LineShift) {
        reasons.push(reason("LINE_SHIFT_NOT_CARRIED", "the entity moved within its file, but the reviewer did not allow line shifts to keep the review"));
    }
    if moved_file && !carry.contains(&Carry::FileMove) {
        reasons.push(reason("MOVE_NOT_CARRIED", format!("the identical entity moved to {}, but the reviewer did not allow moves to keep the review", entity.path)));
    }
    moved
}

/** Resolve a binding in an index
 * Input
    - binding: &Binding - reviewed binding
    - carry: &[Carry] - what may move without a fresh review
    - index: &'a Index - index of the worktree now
 * Output
    - Resolution<'a>
*/
pub(crate) fn resolve<'a>(binding: &Binding, carry: &[Carry], index: &'a Index) -> Resolution<'a> {
    let mut reasons = Vec::new();
    if index.pending.contains(&binding.locator.path) {
        reasons.push(reason("INDEX_INCOMPLETE", format!("{} was not indexed before the deadline; run 'crane anchor refresh' (or retry) for current facts", binding.locator.path)));
        return Resolution {
            binding: BindingState::Unresolved,
            review: ReviewState::Stale,
            entity: None,
            candidates: Vec::new(),
            copies: Vec::new(),
            reasons,
            locator_moved: false,
        };
    }
    let same =
        |entity: &&Entity| entity.kind == binding.kind && entity.qualified == binding.qualified;
    let identical = |entity: &&Entity| {
        same(entity)
            && entity.signature == binding.signature
            && entity.syntax_fingerprint == binding.syntax_fingerprint
    };
    // 1. Where it was bound: same file (module), kind, qualified name, and overload
    let here = index
        .entities
        .iter()
        .filter(|entity| entity.module == binding.module && same(entity))
        .collect::<Vec<_>>();
    let exact = here
        .iter()
        .filter(|entity| entity.overload == binding.overload)
        .copied()
        .collect::<Vec<_>>();
    if let [entity] = exact.as_slice() {
        let moved = compare(binding, carry, entity, index, false, &mut reasons);
        let copies = index
            .entities
            .iter()
            .filter(|other| {
                other.key() != entity.key()
                    && other.syntax_fingerprint == binding.syntax_fingerprint
                    && same(other)
            })
            .collect::<Vec<_>>();
        if !copies.is_empty() {
            reasons.push(reason(
                "COPY_EXISTS",
                format!(
                    "an identical copy exists in {}; the anchor stays on the original",
                    copies
                        .iter()
                        .map(|copy| copy.path.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        let stale = reasons.iter().any(|reason| reason.code != "COPY_EXISTS");
        return Resolution {
            binding: BindingState::Resolved,
            review: if stale {
                ReviewState::Stale
            } else {
                ReviewState::Current
            },
            entity: Some(entity),
            candidates: Vec::new(),
            copies,
            reasons,
            locator_moved: moved,
        };
    }
    // 2. A verified move: exactly one identical entity anywhere
    let moved = index.entities.iter().filter(identical).collect::<Vec<_>>();
    match moved.as_slice() {
        [entity] => {
            let locator = compare(
                binding,
                carry,
                entity,
                index,
                entity.module != binding.module,
                &mut reasons,
            );
            reasons.insert(0, reason("VERIFIED_MOVE", format!("the identical entity is now in {} (same kind, name, signature, and syntax fingerprint)", entity.path)));
            let stale = reasons.iter().any(|reason| reason.code != "VERIFIED_MOVE");
            return Resolution {
                binding: BindingState::Relocated,
                review: if stale {
                    ReviewState::Stale
                } else {
                    ReviewState::Current
                },
                entity: Some(entity),
                candidates: Vec::new(),
                copies: Vec::new(),
                reasons,
                locator_moved: locator,
            };
        }
        [] => {}
        many => {
            reasons.push(reason("DUPLICATED_BODY", format!("{} identical candidates exist ({}); none is chosen, protection stays, and a person rebinds it", many.len(), many.iter().map(|entity| entity.path.as_str()).collect::<Vec<_>>().join(", "))));
            return Resolution {
                binding: BindingState::Ambiguous,
                review: ReviewState::Stale,
                entity: None,
                candidates: many.to_vec(),
                copies: Vec::new(),
                reasons,
                locator_moved: false,
            };
        }
    }
    if exact.len() > 1 || (exact.is_empty() && here.len() > 1) {
        reasons.push(reason(
            "OVERLOAD_AMBIGUOUS",
            format!(
                "{} has {} candidates in {}; a person rebinds it",
                binding.qualified,
                here.len(),
                binding.locator.path
            ),
        ));
        return Resolution {
            binding: BindingState::Ambiguous,
            review: ReviewState::Stale,
            entity: None,
            candidates: here,
            copies: Vec::new(),
            reasons,
            locator_moved: false,
        };
    }
    // 3. Unresolved: offer renames (same body, other name) and rewrites (same name, other body)
    let mut candidates = index
        .entities
        .iter()
        .filter(|entity| {
            entity.kind == binding.kind
                && (entity.shape_fingerprint == binding.shape_fingerprint
                    || entity.qualified == binding.qualified)
        })
        .collect::<Vec<_>>();
    candidates.sort_by_key(|entity| entity.key());
    let file_present = index.files.contains_key(&binding.locator.path);
    reasons.push(if candidates.is_empty() {
        reason(
            if file_present { "ENTITY_MISSING" } else { "FILE_MISSING" },
            if file_present {
                format!("{} is no longer in {} (deleted, renamed, or split)", binding.qualified, binding.locator.path)
            } else {
                format!("{} no longer exists, and {} is found nowhere else", binding.locator.path, binding.qualified)
            },
        )
    } else {
        reason("REBIND_CANDIDATES", format!("{} is not where it was; {} candidate(s) with the same body or name exist, and a person decides with 'crane anchor rebind'", binding.qualified, candidates.len()))
    });
    Resolution {
        binding: BindingState::Unresolved,
        review: ReviewState::Stale,
        entity: None,
        candidates,
        copies: Vec::new(),
        reasons,
        locator_moved: false,
    }
}
