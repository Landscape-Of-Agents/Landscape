// The delta: which entities a change touches, resolved on both sides, and what changed inside each.
// A changed range belongs to the innermost entity holding it on its side. Base and candidate
// entities are paired by kind and qualified name (in the renamed file when the file moved), then by
// shape fingerprint (a rename keeps the shape, a move keeps the name). A pair whose tokens are equal
// ignoring formatting is formatting only; a pair whose tokens differ only in literals is a literal
// change; otherwise the extracted facts are compared: reads, writes, calls, parameters, signature,
// values, routes, queries, and events. A removed read and an added read on the same receiver are a
// field substitution, which is all the delta claims: whether that changes business timing is for a
// reviewed rule or a test to say (analyze.rs).

use std::collections::{BTreeMap, BTreeSet};

use crate::anchor::extract::lexer::{tokenize, Kind};
use crate::anchor::extract::{Entity, EntityKind, Fact};
use crate::anchor::index::Index;
use crate::trust::crypto::digest;

use super::evidence::Book;
use super::graph::Graph;
use super::model::{Changed, Detail, Location};
use super::snapshot::FileChange;

/** One changed entity with the positions of its two sides
 * Fields
    - changed: Changed - the report entry
    - old: Option<usize> - position in the base index
    - new: Option<usize> - position in the candidate index
*/
#[derive(Debug, Clone)]
pub(crate) struct Touched {
    pub(crate) changed: Changed,
    pub(crate) old: Option<usize>,
    pub(crate) new: Option<usize>,
}

/** The result of comparing the sides
 * Fields
    - touched: Vec<Touched> - changed entities
    - unanalyzed: Vec<String> - changed files no adapter reads
    - top_level: Vec<(String, usize)> - changed ranges outside any entity (file, first line)
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Delta {
    pub(crate) touched: Vec<Touched>,
    pub(crate) unanalyzed: Vec<String>,
    pub(crate) top_level: Vec<(String, usize)>,
}

/** Report whether a range overlaps an entity (an insertion point counts when it falls inside)
 * Input
    - entity: &Entity - entity
    - start: usize - first line
    - len: usize - lines (0: an insertion after start)
 * Output
    - bool
*/
fn overlaps(entity: &Entity, start: usize, len: usize) -> bool {
    if len == 0 {
        return start >= entity.start_line && start < entity.end_line;
    }
    let end = start + len - 1;
    start <= entity.end_line && end >= entity.start_line
}

/** The innermost entities holding each changed range of one side of a file
 * Input
    - index: &Index - the side's index
    - path: &str - file
    - ranges: &[(usize, usize)] - (start, len) ranges
 * Output
    - (BTreeSet<usize>, Vec<usize>) entity positions, and the first lines of ranges outside every
      entity
*/
fn innermost(
    index: &Index,
    path: &str,
    ranges: &[(usize, usize)],
) -> (BTreeSet<usize>, Vec<usize>) {
    let mut found = BTreeSet::new();
    let mut outside = Vec::new();
    for (start, len) in ranges {
        let best = index
            .entities
            .iter()
            .enumerate()
            .filter(|(_, entity)| entity.path == path && entity.kind != EntityKind::Object)
            .filter(|(_, entity)| overlaps(entity, *start, *len))
            .min_by_key(|(_, entity)| (entity.height(), std::cmp::Reverse(entity.start_line)))
            .map(|(position, _)| position);
        match best {
            Some(position) => {
                found.insert(position);
            }
            None if *len > 0 => outside.push(*start),
            None => {}
        }
    }
    (found, outside)
}

/** A location of an entity on a side
 * Input
    - side: &str - base or candidate
    - entity: &Entity - entity
 * Output
    - Location
*/
pub(crate) fn location(side: &str, entity: &Entity) -> Location {
    Location {
        side: side.into(),
        path: entity.path.clone(),
        start_line: entity.start_line,
        end_line: entity.end_line,
        qualified: Some(entity.qualified.clone()),
    }
}

/** Facts of a kind, as a value -> first line map
 * Input
    - facts: &[Fact] - facts
    - kind: &str - fact kind
 * Output
    - BTreeMap<String, usize>
*/
fn facts_of(facts: &[Fact], kind: &str) -> BTreeMap<String, usize> {
    let mut found = BTreeMap::new();
    for fact in facts.iter().filter(|fact| fact.kind == kind) {
        found
            .entry(fact.value.clone())
            .or_insert(fact.span.start_line);
    }
    found
}

/** The receiver of a field path ("ticket" of "ticket.createdAt")
 * Input
    - value: &str - field path
 * Output
    - &str
*/
fn receiver(value: &str) -> &str {
    value.rsplit_once('.').map_or(value, |(base, _)| base)
}

/** Report whether two entity sources differ only in literal tokens (strings, templates, numbers)
 * Input
    - before: &str - old source
    - after: &str - new source
 * Output
    - bool
*/
fn literal_only(before: &str, after: &str) -> bool {
    let old = tokenize(before);
    let new = tokenize(after);
    if old.len() != new.len() || old.is_empty() {
        return false;
    }
    let mut differs = false;
    for (left, right) in old.iter().zip(new.iter()) {
        if left.text == right.text {
            continue;
        }
        differs = true;
        let literal = |kind: Kind| matches!(kind, Kind::Str | Kind::Template | Kind::Number);
        if !(literal(left.kind) && literal(right.kind)) {
            return false;
        }
    }
    differs
}

/** Report whether an entity is public: an endpoint, exported, or a member of an exported class
 * Input
    - index: &Index - its side
    - entity: &Entity - entity
 * Output
    - bool
*/
fn public(index: &Index, entity: &Entity) -> bool {
    if entity.kind == EntityKind::Endpoint {
        return true;
    }
    let text = index
        .texts
        .get(&entity.path)
        .map(String::as_str)
        .unwrap_or_default();
    let line = |number: usize| {
        text.lines()
            .nth(number.saturating_sub(1))
            .unwrap_or_default()
    };
    if line(entity.start_line).trim_start().starts_with("export") {
        return true;
    }
    entity.enclosing.as_deref().is_some_and(|owner| {
        index.entities.iter().any(|other| {
            other.path == entity.path
                && other.qualified == owner
                && line(other.start_line).trim_start().starts_with("export")
        }) && !text
            .lines()
            .nth(entity.start_line.saturating_sub(1))
            .unwrap_or_default()
            .trim_start()
            .starts_with("private")
    })
}

/** Compare the facts of a pair and describe what changed
 * Input
    - book: &mut Book - evidence
    - old: &Entity - base entity
    - new: &Entity - candidate entity
    - base: (&Index, &Graph) - base side
    - candidate: (&Index, &Graph) - candidate side
 * Output
    - Vec<Detail>
*/
fn details(
    book: &mut Book,
    old: &Entity,
    new: &Entity,
    base: (&Index, &Graph),
    candidate: (&Index, &Graph),
) -> Vec<Detail> {
    let mut details = Vec::new();
    let fact_evidence =
        |book: &mut Book, side: &str, entity: &Entity, line: usize, label: String| {
            book.add(
                "fact",
                label,
                Some(Location {
                    side: side.into(),
                    path: entity.path.clone(),
                    start_line: line,
                    end_line: line,
                    qualified: Some(entity.qualified.clone()),
                }),
                None,
            )
        };
    // Reads: a removed and an added read on the same receiver are a substitution
    let old_reads = facts_of(&old.facts, "reads");
    let new_reads = facts_of(&new.facts, "reads");
    let removed = old_reads
        .keys()
        .filter(|value| !new_reads.contains_key(*value))
        .cloned()
        .collect::<Vec<_>>();
    let added = new_reads
        .keys()
        .filter(|value| !old_reads.contains_key(*value))
        .cloned()
        .collect::<Vec<_>>();
    let mut paired = BTreeSet::new();
    for before in &removed {
        if let Some(after) = added
            .iter()
            .find(|after| receiver(after) == receiver(before) && !paired.contains(*after))
        {
            paired.insert(after.clone());
            paired.insert(before.clone());
            let left = fact_evidence(
                book,
                "base",
                old,
                old_reads[before],
                format!("{} reads {before}", old.name),
            );
            let right = fact_evidence(
                book,
                "candidate",
                new,
                new_reads[after],
                format!("{} reads {after}", new.name),
            );
            details.push(Detail {
                kind: "field_substitution".into(),
                before: Some(before.clone()),
                after: Some(after.clone()),
                evidence: vec![left, right],
            });
        }
    }
    for value in removed.iter().filter(|value| !paired.contains(*value)) {
        let evidence = fact_evidence(
            book,
            "base",
            old,
            old_reads[value],
            format!("{} read {value}", old.name),
        );
        details.push(Detail {
            kind: "reads_removed".into(),
            before: Some(value.clone()),
            after: None,
            evidence: vec![evidence],
        });
    }
    for value in added.iter().filter(|value| !paired.contains(*value)) {
        let evidence = fact_evidence(
            book,
            "candidate",
            new,
            new_reads[value],
            format!("{} reads {value}", new.name),
        );
        details.push(Detail {
            kind: "reads_added".into(),
            before: None,
            after: Some(value.clone()),
            evidence: vec![evidence],
        });
    }
    // Writes and calls
    for (kind, label) in [("writes", "writes"), ("calls", "calls")] {
        let before = facts_of(&old.facts, kind);
        let after = facts_of(&new.facts, kind);
        for (value, line) in after
            .iter()
            .filter(|(value, _)| !before.contains_key(*value))
        {
            let evidence = fact_evidence(
                book,
                "candidate",
                new,
                *line,
                format!("{} {label} {value}", new.name),
            );
            details.push(Detail {
                kind: format!("{kind}_added"),
                before: None,
                after: Some(value.clone()),
                evidence: vec![evidence],
            });
        }
        for (value, line) in before
            .iter()
            .filter(|(value, _)| !after.contains_key(*value))
        {
            let evidence = fact_evidence(
                book,
                "base",
                old,
                *line,
                format!("{} {label} {value}", old.name),
            );
            details.push(Detail {
                kind: format!("{kind}_removed"),
                before: Some(value.clone()),
                after: None,
                evidence: vec![evidence],
            });
        }
    }
    // Parameters and the signature
    for param in old
        .params
        .iter()
        .filter(|param| !new.params.contains(param))
    {
        let evidence = fact_evidence(
            book,
            "base",
            old,
            old.start_line,
            format!("{} took parameter {param}", old.name),
        );
        details.push(Detail {
            kind: "parameter_removed".into(),
            before: Some(param.clone()),
            after: None,
            evidence: vec![evidence],
        });
    }
    for param in new
        .params
        .iter()
        .filter(|param| !old.params.contains(param))
    {
        let evidence = fact_evidence(
            book,
            "candidate",
            new,
            new.start_line,
            format!("{} takes parameter {param}", new.name),
        );
        details.push(Detail {
            kind: "parameter_added".into(),
            before: None,
            after: Some(param.clone()),
            evidence: vec![evidence],
        });
    }
    let squeeze = |text: &str| text.split_whitespace().collect::<String>();
    if squeeze(&old.signature) != squeeze(&new.signature) && old.params == new.params {
        let evidence = fact_evidence(
            book,
            "candidate",
            new,
            new.start_line,
            format!("signature {}", new.signature),
        );
        details.push(Detail {
            kind: "signature".into(),
            before: Some(old.signature.clone()),
            after: Some(new.signature.clone()),
            evidence: vec![evidence],
        });
    }
    // Values, routes, queries
    let value_of = |entity: &Entity| {
        entity
            .facts
            .iter()
            .find(|fact| fact.kind == "value")
            .map(|fact| fact.value.clone())
    };
    if old.kind == EntityKind::Property && value_of(old) != value_of(new) {
        let evidence = fact_evidence(
            book,
            "candidate",
            new,
            new.start_line,
            format!("{} value", new.qualified),
        );
        details.push(Detail {
            kind: "value".into(),
            before: value_of(old),
            after: value_of(new),
            evidence: vec![evidence],
        });
    }
    if old.route != new.route {
        let evidence = fact_evidence(
            book,
            "candidate",
            new,
            new.start_line,
            format!("route of {}", new.qualified),
        );
        details.push(Detail {
            kind: "route".into(),
            before: old
                .route
                .as_ref()
                .map(|route| format!("{} {}", route.verb, route.route)),
            after: new
                .route
                .as_ref()
                .map(|route| format!("{} {}", route.verb, route.route)),
            evidence: vec![evidence],
        });
    }
    if old.sql != new.sql {
        let evidence = fact_evidence(
            book,
            "candidate",
            new,
            new.start_line,
            format!("query of {}", new.qualified),
        );
        let shape = |entity: &Entity| {
            entity
                .sql
                .as_ref()
                .map(|sql| format!("{} {}", sql.operation, sql.tables.join(", ")))
        };
        details.push(Detail {
            kind: "query".into(),
            before: shape(old),
            after: shape(new),
            evidence: vec![evidence],
        });
    }
    // Events
    let events = |graph: &Graph, entity: &Entity| {
        graph
            .find(&entity.key())
            .and_then(|node| graph.events.get(&node))
            .map(|list| {
                list.iter()
                    .map(|(event, how)| (graph.nodes[*event].label.clone(), how.clone()))
                    .collect::<BTreeSet<_>>()
            })
            .unwrap_or_default()
    };
    let old_events = events(base.1, old);
    let new_events = events(candidate.1, new);
    for (event, how) in new_events.difference(&old_events) {
        let evidence = fact_evidence(
            book,
            "candidate",
            new,
            new.start_line,
            format!("{} {how} {event}", new.name),
        );
        details.push(Detail {
            kind: format!(
                "event_{}",
                if how == "produces" {
                    "produced"
                } else {
                    "consumed"
                }
            ),
            before: None,
            after: Some(event.clone()),
            evidence: vec![evidence],
        });
    }
    // Nothing the facts show: a literal change, or a body change that may alter behavior without
    // any interface change
    if details.is_empty() {
        let before = base.0.source(old);
        let after = candidate.0.source(new);
        let evidence = book.add(
            "diff",
            format!("{} changed", new.qualified),
            Some(location("candidate", new)),
            None,
        );
        details.push(Detail {
            kind: if literal_only(&before, &after) {
                "literal"
            } else {
                "body"
            }
            .into(),
            before: None,
            after: None,
            evidence: vec![evidence],
        });
    }
    details
}

/** The stable id of a changed entity
 * Input
    - old: Option<&Entity> - base side
    - new: Option<&Entity> - candidate side
 * Output
    - String
*/
fn changed_id(old: Option<&Entity>, new: Option<&Entity>) -> String {
    let identity = format!(
        "{}|{}",
        old.map(Entity::key).unwrap_or_default(),
        new.map(Entity::key).unwrap_or_default()
    );
    format!(
        "c-{}",
        &digest("impact/changed/v1", &[identity.as_bytes()])[..12]
    )
}

/** Compare the sides
 * Input
    - book: &mut Book - evidence
    - changes: &[FileChange] - git's changed files and ranges
    - base: (&Index, &Graph) - base side
    - candidate: (&Index, &Graph) - candidate side
 * Output
    - Delta
*/
pub(crate) fn compare(
    book: &mut Book,
    changes: &[FileChange],
    base: (&Index, &Graph),
    candidate: (&Index, &Graph),
) -> Delta {
    let mut delta = Delta::default();
    let mut olds = BTreeSet::new();
    let mut news = BTreeSet::new();
    let mut renamed_files = BTreeMap::new();
    for change in changes {
        let path = change
            .new_path
            .as_ref()
            .or(change.old_path.as_ref())
            .cloned()
            .unwrap_or_default();
        let analyzed = change
            .old_path
            .as_deref()
            .is_some_and(crate::anchor::extract::supported)
            || change
                .new_path
                .as_deref()
                .is_some_and(crate::anchor::extract::supported);
        if !analyzed {
            if !path.to_ascii_lowercase().ends_with(".sql") && !path.starts_with(".crane/") {
                delta.unanalyzed.push(path);
            }
            continue;
        }
        if let (Some(old), Some(new)) = (&change.old_path, &change.new_path) {
            if old != new {
                renamed_files.insert(old.clone(), new.clone());
            }
        }
        if let Some(old_path) = &change.old_path {
            let ranges = if change.status == "deleted"
                || (change.status == "renamed" && change.hunks.is_empty())
            {
                // A deleted file: everything in it; a pure rename: everything, to pair moves
                base.0
                    .entities
                    .iter()
                    .filter(|entity| entity.path == *old_path)
                    .map(|entity| (entity.start_line, entity.height()))
                    .collect::<Vec<_>>()
            } else {
                change
                    .hunks
                    .iter()
                    .map(|hunk| (hunk.old_start, hunk.old_len))
                    .collect()
            };
            olds.extend(innermost(base.0, old_path, &ranges).0);
        }
        if let Some(new_path) = &change.new_path {
            let ranges = if change.status == "added"
                || (change.status == "renamed" && change.hunks.is_empty())
            {
                candidate
                    .0
                    .entities
                    .iter()
                    .filter(|entity| entity.path == *new_path)
                    .map(|entity| (entity.start_line, entity.height()))
                    .collect::<Vec<_>>()
            } else {
                change
                    .hunks
                    .iter()
                    .map(|hunk| (hunk.new_start, hunk.new_len))
                    .collect()
            };
            let (found, outside) = innermost(candidate.0, new_path, &ranges);
            news.extend(found);
            for line in outside {
                delta.top_level.push((new_path.clone(), line));
            }
        }
    }
    let old_entity = |position: usize| &base.0.entities[position];
    let new_entity = |position: usize| &candidate.0.entities[position];
    let same = |old: &Entity, new: &Entity| {
        let mapped = renamed_files.get(&old.path).unwrap_or(&old.path);
        old.kind == new.kind
            && old.qualified == new.qualified
            && old.overload == new.overload
            && *mapped == new.path
    };
    // Pair: same identity (changed on both sides), or the counterpart of a changed entity on the
    // other side that did not change position
    let mut pairs: Vec<(Option<usize>, Option<usize>)> = Vec::new();
    let mut used_new = BTreeSet::new();
    let mut used_old = BTreeSet::new();
    for old in &olds {
        let counterpart = candidate
            .0
            .entities
            .iter()
            .position(|new| same(old_entity(*old), new));
        if let Some(new) = counterpart {
            used_new.insert(new);
            used_old.insert(*old);
            pairs.push((Some(*old), Some(new)));
        }
    }
    for new in &news {
        if used_new.contains(new) {
            continue;
        }
        if let Some(old) = base
            .0
            .entities
            .iter()
            .position(|old| same(old, new_entity(*new)))
        {
            if used_old.insert(old) {
                used_new.insert(*new);
                pairs.push((Some(old), Some(*new)));
            }
        }
    }
    // Unpaired: a rename (same shape, new name) or a move (same name and shape, new file)
    let lonely_old = olds
        .iter()
        .copied()
        .filter(|old| !used_old.contains(old))
        .collect::<Vec<_>>();
    let lonely_new = news
        .iter()
        .copied()
        .filter(|new| !used_new.contains(new))
        .collect::<Vec<_>>();
    let mut matched_new = BTreeSet::new();
    for old in lonely_old {
        let entity = old_entity(old);
        let partner = lonely_new.iter().copied().find(|new| {
            !matched_new.contains(new)
                && new_entity(*new).kind == entity.kind
                && (new_entity(*new).shape_fingerprint == entity.shape_fingerprint
                    || (new_entity(*new).qualified == entity.qualified
                        && new_entity(*new).syntax_fingerprint == entity.syntax_fingerprint))
        });
        match partner {
            Some(new) => {
                matched_new.insert(new);
                pairs.push((Some(old), Some(new)));
            }
            None => pairs.push((Some(old), None)),
        }
    }
    for new in lonely_new
        .into_iter()
        .filter(|new| !matched_new.contains(new))
    {
        pairs.push((None, Some(new)));
    }
    for (old, new) in pairs {
        let old_ref = old.map(old_entity);
        let new_ref = new.map(new_entity);
        let entity = new_ref.or(old_ref).unwrap_or_else(|| unreachable!());
        let (change, details) = match (old_ref, new_ref) {
            (Some(left), Some(right)) => {
                if left.source_digest == right.source_digest
                    && left.path == right.path
                    && left.qualified == right.qualified
                {
                    continue;
                }
                if left.name != right.name && left.shape_fingerprint == right.shape_fingerprint {
                    let evidence = book.add(
                        "diff",
                        format!("{} renamed to {}", left.qualified, right.qualified),
                        Some(location("candidate", right)),
                        None,
                    );
                    (
                        "renamed",
                        vec![Detail {
                            kind: "renamed".into(),
                            before: Some(left.qualified.clone()),
                            after: Some(right.qualified.clone()),
                            evidence: vec![evidence],
                        }],
                    )
                } else if left.syntax_fingerprint == right.syntax_fingerprint {
                    let kind = if left.path == right.path {
                        "formatting"
                    } else {
                        "moved"
                    };
                    let evidence = book.add(
                        "diff",
                        format!(
                            "{} {}",
                            right.qualified,
                            if kind == "moved" {
                                "moved"
                            } else {
                                "reformatted"
                            }
                        ),
                        Some(location("candidate", right)),
                        None,
                    );
                    (
                        kind,
                        vec![Detail {
                            kind: kind.into(),
                            before: Some(left.path.clone()),
                            after: Some(right.path.clone()),
                            evidence: vec![evidence],
                        }],
                    )
                } else {
                    let mut found = details(book, left, right, base, candidate);
                    if left.path != right.path {
                        found.insert(
                            0,
                            Detail {
                                kind: "moved".into(),
                                before: Some(left.path.clone()),
                                after: Some(right.path.clone()),
                                evidence: Vec::new(),
                            },
                        );
                    }
                    ("modified", found)
                }
            }
            (Some(left), None) => {
                let evidence = book.add(
                    "diff",
                    format!("{} removed", left.qualified),
                    Some(location("base", left)),
                    None,
                );
                (
                    "removed",
                    vec![Detail {
                        kind: "removed".into(),
                        before: Some(left.qualified.clone()),
                        after: None,
                        evidence: vec![evidence],
                    }],
                )
            }
            (None, Some(right)) => {
                let evidence = book.add(
                    "diff",
                    format!("{} added", right.qualified),
                    Some(location("candidate", right)),
                    None,
                );
                (
                    "added",
                    vec![Detail {
                        kind: "added".into(),
                        before: None,
                        after: Some(right.qualified.clone()),
                        evidence: vec![evidence],
                    }],
                )
            }
            (None, None) => continue,
        };
        let is_public = new_ref.map_or_else(
            || old_ref.is_some_and(|left| public(base.0, left)),
            |right| public(candidate.0, right),
        );
        delta.touched.push(Touched {
            changed: Changed {
                id: changed_id(old_ref, new_ref),
                kind: entity.kind.name().into(),
                qualified: entity.qualified.clone(),
                name: entity.name.clone(),
                change: change.into(),
                old: old_ref.map(|left| location("base", left)),
                new: new_ref.map(|right| location("candidate", right)),
                public: is_public,
                signature: entity.signature.clone(),
                details,
            },
            old,
            new,
        });
    }
    // A class whose members changed is reported through the members; keep it only when the class
    // itself changed outside them
    let members = delta
        .touched
        .iter()
        .filter_map(|touched| {
            let entity = touched
                .new
                .map(new_entity)
                .or(touched.old.map(old_entity))?;
            entity
                .enclosing
                .clone()
                .map(|owner| (entity.path.clone(), owner))
        })
        .collect::<BTreeSet<_>>();
    delta.touched.retain(|touched| {
        let entity = touched.new.map(new_entity).or(touched.old.map(old_entity));
        !entity.is_some_and(|entity| {
            entity.kind == EntityKind::Class
                && members.contains(&(entity.path.clone(), entity.qualified.clone()))
        })
    });
    delta
        .touched
        .sort_by(|left, right| left.changed.id.cmp(&right.changed.id));
    delta.unanalyzed.sort();
    delta.unanalyzed.dedup();
    delta
}
