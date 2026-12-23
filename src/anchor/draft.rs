// Drafts: a person (or an agent, through its hook) proposes an anchor for one entity. The entity is
// chosen from a cursor, a highlighted range, or a symbol: the smallest entity containing it, with a
// breadcrumb of the entities around it (method, class, object, endpoint, query) to choose a wider
// one. The draft holds the binding the analyzer built, the facts it can cite, and the authored
// intent; it is an unsigned file in .crane/drafts/anchors/ID.json and grants nothing. Reviewing it
// (store.rs) is what makes a version.

use std::fs;
use std::path::PathBuf;

use serde_json::{json, Value};

use super::extract::{Entity, EntityKind};
use super::index::Index;
use super::model::{
    Binding, Book, Carry, Draft, DraftStatus, Intent, Linked, Locator, Mode, Purpose, Suggestion,
    Version, DRAFT_FORMAT,
};
use crate::governance::workspace::Workspace;
use crate::platform::files::write_atomic;
use crate::platform::io_error;

/** Most linked dependencies recorded per binding */
const MAX_LINKED: usize = 12;

/** Where a person pointed
 * Variants
    - Line(path, line) - a cursor
    - Range(path, start, end) - highlighted lines
    - Symbol(text) - "Type.method" or "path:Type.method"
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum At {
    Line(String, usize),
    Range(String, usize, usize),
    Symbol(String),
}

impl At {
    /** Parse "path:line", "path:start-end", or a symbol
     * Input
        - text: &str - what was given
     * Output
        - At
    */
    pub(crate) fn parse(text: &str) -> Self {
        if let Some((path, place)) = text.rsplit_once(':') {
            if let Some((start, end)) = place.split_once('-') {
                if let (Ok(start), Ok(end)) = (start.parse(), end.parse()) {
                    return Self::Range(path.replace('\\', "/"), start, end);
                }
            }
            if let Ok(line) = place.parse() {
                return Self::Line(path.replace('\\', "/"), line);
            }
        }
        Self::Symbol(text.to_string())
    }
}

/** Locate the entity a person pointed at, and the breadcrumb of entities around it
 * Input
    - index: &'a Index - index
    - at: &At - where
 * Output
    - Result<Vec<&'a Entity>, String> the breadcrumb, smallest (most specific) first
    - Error naming what was not found, or the candidates of an ambiguous symbol
*/
pub(crate) fn locate<'a>(index: &'a Index, at: &At) -> Result<Vec<&'a Entity>, String> {
    match at {
        At::Line(path, line) => {
            let found = index.at(path, *line);
            if found.is_empty() {
                Err(if index.files.contains_key(path) {
                    format!("no supported entity contains {path}:{line} (functions, methods, classes, objects, properties, routes, queries)")
                } else {
                    format!("{path} is not indexed (unsupported language, ignored, or missing)")
                })
            } else {
                Ok(found
                    .into_iter()
                    .filter(|entity| entity.kind != EntityKind::Test)
                    .collect())
            }
        }
        At::Range(path, start, end) => {
            let mut found = index
                .entities
                .iter()
                .filter(|entity| {
                    entity.path == *path
                        && entity.start_line <= *start
                        && entity.end_line >= *end
                        && entity.kind != EntityKind::Test
                })
                .collect::<Vec<_>>();
            found.sort_by_key(|entity| (entity.height(), std::cmp::Reverse(entity.start_line)));
            if found.is_empty() {
                Err(format!("no supported entity contains {path}:{start}-{end}"))
            } else {
                Ok(found)
            }
        }
        At::Symbol(symbol) => {
            let found = index.named(symbol);
            match found.as_slice() {
                [] => Err(format!(
                    "{symbol} matches no entity in the index; give path:Symbol or path:line"
                )),
                [single] => {
                    let mut crumbs = index.at(&single.path, single.start_line);
                    crumbs.retain(|entity| {
                        entity.start_line <= single.start_line && entity.end_line >= single.end_line
                    });
                    crumbs.sort_by_key(|entity| {
                        (entity.height(), std::cmp::Reverse(entity.start_line))
                    });
                    if let Some(position) = crumbs
                        .iter()
                        .position(|entity| entity.key() == single.key())
                    {
                        crumbs.drain(..position);
                    }
                    Ok(crumbs)
                }
                many => Err(format!(
                    "{symbol} is ambiguous ({} entities: {}); qualify it as path:{symbol}",
                    many.len(),
                    many.iter()
                        .map(|entity| format!("{}:{}", entity.path, entity.qualified))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            }
        }
    }
}

/** The dependencies a binding records: functions and methods its calls resolve to uniquely (in the
 * same module first, then in the repository)
 * Input
    - entity: &Entity - entity
    - index: &Index - index
 * Output
    - Vec<Linked>
*/
pub(crate) fn linked(entity: &Entity, index: &Index) -> Vec<Linked> {
    let mut found = Vec::new();
    for fact in entity.facts.iter().filter(|fact| fact.kind == "calls") {
        let name = fact.value.rsplit('.').next().unwrap_or(&fact.value);
        let callable = |candidate: &&Entity| {
            matches!(candidate.kind, EntityKind::Function | EntityKind::Method)
                && candidate.name == name
                && candidate.key() != entity.key()
        };
        let local = index
            .entities
            .iter()
            .filter(|candidate| candidate.module == entity.module)
            .filter(callable)
            .collect::<Vec<_>>();
        let global = index.entities.iter().filter(callable).collect::<Vec<_>>();
        let chosen = match (local.as_slice(), global.as_slice()) {
            ([single], _) | ([], [single]) => Some(*single),
            _ => None,
        };
        if let Some(target) = chosen {
            if !found
                .iter()
                .any(|link: &Linked| link.qualified == target.qualified && link.path == target.path)
            {
                found.push(Linked {
                    kind: target.kind,
                    qualified: target.qualified.clone(),
                    path: target.path.clone(),
                    syntax_fingerprint: target.syntax_fingerprint.clone(),
                });
            }
        }
        if found.len() >= MAX_LINKED {
            break;
        }
    }
    found
}

/** Build the binding of an entity at the index's revision
 * Input
    - repository_id: &str - repository identity
    - entity: &Entity - entity
    - index: &Index - index
 * Output
    - Binding
*/
pub(crate) fn binding(repository_id: &str, entity: &Entity, index: &Index) -> Binding {
    Binding {
        repository_id: repository_id.into(),
        language: entity.language.clone(),
        kind: entity.kind,
        module: entity.module.clone(),
        name: entity.name.clone(),
        qualified: entity.qualified.clone(),
        enclosing: entity.enclosing.clone(),
        overload: entity.overload,
        signature: entity.signature.clone(),
        overloads: entity.overloads.clone(),
        syntax_fingerprint: entity.syntax_fingerprint.clone(),
        shape_fingerprint: entity.shape_fingerprint.clone(),
        source_digest: entity.source_digest.clone(),
        locator: Locator {
            path: entity.path.clone(),
            start_line: entity.start_line,
            end_line: entity.end_line,
        },
        linked: linked(entity, index),
        route: entity.route.clone(),
        sql: entity.sql.clone(),
        index_revision: index.revision.clone(),
        analyzer: entity.analyzer.clone(),
    }
}

/** A title inferred from an entity's name: "canEscalate" becomes "Can escalate"
 * Input
    - entity: &Entity - entity
 * Output
    - String
*/
pub(crate) fn inferred_title(entity: &Entity) -> String {
    if matches!(entity.kind, EntityKind::Endpoint | EntityKind::Query) {
        return entity.name.clone();
    }
    let mut words = String::new();
    for (position, character) in entity.name.chars().enumerate() {
        if character == '_' || character == '-' {
            words.push(' ');
        } else if character.is_uppercase() && position > 0 {
            words.push(' ');
            words.extend(character.to_lowercase());
        } else if position == 0 {
            words.extend(character.to_uppercase());
        } else {
            words.push(character);
        }
    }
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/** The folder of anchor drafts
 * Input
    - workspace: &Workspace - repository
 * Output
    - PathBuf
*/
pub(crate) fn folder(workspace: &Workspace) -> PathBuf {
    workspace.file("drafts").join("anchors")
}

/** The file of one draft
 * Input
    - workspace: &Workspace - repository
    - id: &str - anchor id
 * Output
    - Result<PathBuf, String>
    - Error if the id is not an anchor id
*/
fn file(workspace: &Workspace, id: &str) -> Result<PathBuf, String> {
    if !super::model::is_anchor_id(id) {
        return Err(format!("'{id}' is not an anchor id (a-N)"));
    }
    Ok(folder(workspace).join(format!("{id}.json")))
}

/** Load a draft
 * Input
    - workspace: &Workspace - repository
    - id: &str - anchor id
 * Output
    - Result<Option<Draft>, String>
*/
pub(crate) fn load(workspace: &Workspace, id: &str) -> Result<Option<Draft>, String> {
    let path = file(workspace, id)?;
    match fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!(".crane/drafts/anchors/{id}.json is malformed ({error})")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(error)),
    }
}

/** Save a draft
 * Input
    - workspace: &Workspace - repository
    - draft: &Draft - draft
 * Output
    - Result<(), String>
*/
pub(crate) fn save(workspace: &Workspace, draft: &Draft) -> Result<(), String> {
    let path = file(workspace, &draft.anchor_id)?;
    fs::create_dir_all(folder(workspace)).map_err(io_error)?;
    let text = serde_json::to_string_pretty(draft).map_err(io_error)? + "\n";
    write_atomic(&path, text.as_bytes())
}

/** Remove a draft (after it was approved)
 * Input
    - workspace: &Workspace - repository
    - id: &str - anchor id
 * Output
    - Result<(), String>
*/
pub(crate) fn remove(workspace: &Workspace, id: &str) -> Result<(), String> {
    match fs::remove_file(file(workspace, id)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

/** Every draft, in id order, with the files that could not be read
 * Input
    - workspace: &Workspace - repository
 * Output
    - (Vec<Draft>, Vec<String>)
*/
pub(crate) fn all(workspace: &Workspace) -> (Vec<Draft>, Vec<String>) {
    let mut drafts = Vec::new();
    let mut problems = Vec::new();
    if let Ok(entries) = fs::read_dir(folder(workspace)) {
        for entry in entries.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(id) = name.strip_suffix(".json") else {
                continue;
            };
            match load(workspace, id) {
                Ok(Some(draft)) => drafts.push(draft),
                Ok(None) => {}
                Err(error) => problems.push(error),
            }
        }
    }
    drafts.sort_by_key(|draft| super::model::id_number(&draft.anchor_id));
    (drafts, problems)
}

/** The next free anchor id: above every signed and drafted one
 * Input
    - workspace: &Workspace - repository
    - book: &Book - signed store
 * Output
    - String
*/
pub(crate) fn next_id(workspace: &Workspace, book: &Book) -> String {
    let (drafts, _) = all(workspace);
    let highest = drafts
        .iter()
        .map(|draft| super::model::id_number(&draft.anchor_id).0)
        .chain(book.anchors.keys().map(|id| super::model::id_number(id).0))
        .filter(|number| *number != u64::MAX)
        .max()
        .unwrap_or(0);
    format!("a-{}", highest.max(book.next_id.saturating_sub(1)) + 1)
}

/** The fields of a new draft
 * Fields
    - anchor_id: String - id
    - purpose: Purpose - create, update, or rebind
    - base: Option<&'a Version> - the version it changes
    - proposed_by: String - who
    - binding: Binding - binding
    - entity: &'a Entity - the entity (for facts)
    - intent: Intent - intent
    - carry: Vec<Carry> - carry rule
    - suggestion: Option<Suggestion> - an unreviewed suggestion (agent drafts)
    - preview: bool - made from an unsaved buffer
*/
pub(crate) struct NewDraft<'a> {
    pub(crate) anchor_id: String,
    pub(crate) purpose: Purpose,
    pub(crate) base: Option<&'a Version>,
    pub(crate) proposed_by: String,
    pub(crate) binding: Binding,
    pub(crate) entity: &'a Entity,
    pub(crate) intent: Intent,
    pub(crate) carry: Vec<Carry>,
    pub(crate) suggestion: Option<Suggestion>,
    pub(crate) preview: bool,
}

/** Build a draft; a protect or target mode is recorded as a requested policy change that is
 * approved separately from the meaning
 * Input
    - new: NewDraft - fields
    - previous: Option<Draft> - an existing draft of the anchor (its revision is continued)
    - now: u64 - Unix milliseconds
 * Output
    - Draft
*/
pub(crate) fn build(new: NewDraft, previous: Option<Draft>, now: u64) -> Draft {
    let requested_policy = (new.intent.mode != Mode::Guidance).then_some(new.intent.mode);
    let mut suggestions = previous
        .as_ref()
        .map(|draft| draft.suggestions.clone())
        .unwrap_or_default();
    suggestions.extend(new.suggestion);
    Draft {
        format: DRAFT_FORMAT.into(),
        anchor_id: new.anchor_id,
        purpose: new.purpose,
        base_version: new.base.map(|version| version.version),
        revision: previous.as_ref().map_or(1, |draft| draft.revision + 1),
        proposed_by: new.proposed_by,
        proposed_at: now,
        binding: new.binding,
        intent: new.intent,
        facts: new.entity.facts.clone(),
        suggestions,
        carry: new.carry,
        requested_policy,
        status: DraftStatus::Pending,
        notes: previous.map(|draft| draft.notes).unwrap_or_default(),
        preview: new.preview,
    }
}

/** What a draft changes, for the reviewer: the meaning, the binding, and the policy consequences
 * Input
    - base: Option<&Version> - the reviewed version it changes
    - draft: &Draft - draft
 * Output
    - Value {meaning, binding, policy}
*/
pub(crate) fn diff(base: Option<&Version>, draft: &Draft) -> Value {
    let meaning = json!({
        "before": base.map(|version| version.intent.meaning.clone()),
        "after": draft.intent.meaning,
        "changed": base.is_none_or(|version| version.intent.meaning != draft.intent.meaning),
    });
    let mut binding = Vec::new();
    let before = base.map(|version| serde_json::to_value(&version.binding).unwrap_or(Value::Null));
    let after = serde_json::to_value(&draft.binding).unwrap_or(Value::Null);
    for field in [
        "kind",
        "qualified",
        "module",
        "enclosing",
        "signature",
        "overload",
        "syntax_fingerprint",
        "route",
        "sql",
        "linked",
    ] {
        let old = before
            .as_ref()
            .map(|value| value[field].clone())
            .unwrap_or(Value::Null);
        let new = after[field].clone();
        if old != new {
            binding.push(json!({"field": field, "before": old, "after": new}));
        }
    }
    for field in ["owner", "flow", "zone", "tests", "title"] {
        let old = base
            .map(|version| {
                serde_json::to_value(&version.intent).unwrap_or(Value::Null)[field].clone()
            })
            .unwrap_or(Value::Null);
        let new = serde_json::to_value(&draft.intent).unwrap_or(Value::Null)[field].clone();
        if old != new {
            binding.push(json!({"field": field, "before": old, "after": new}));
        }
    }
    let locator = &draft.binding.locator;
    let policy = match draft.requested_policy {
        None => {
            json!({"mode": "guidance", "consequence": "Guidance only: agents are told the meaning; what they may change does not change. Adding a note never widens edit access."})
        }
        Some(Mode::Protect) => {
            json!({"mode": "protect", "consequence": format!("Requests a preserve selection over {}:{}-{} through crane protect. It is approved separately ('crane anchor review {} approve-policy'); until then nothing changes.", locator.path, locator.start_line, locator.end_line, draft.anchor_id)})
        }
        Some(Mode::Target) => {
            json!({"mode": "target", "consequence": format!("Requests a target selection over {}:{}-{} through crane target (change type {}). Approved separately; a target never removes a protection inherited from an enclosing selection.", locator.path, locator.start_line, locator.end_line, draft.intent.change_type.clone().unwrap_or_else(|| "logical_bn".into()))})
        }
        Some(Mode::Guidance) => Value::Null,
    };
    json!({"meaning": meaning, "binding": binding, "policy": policy})
}
