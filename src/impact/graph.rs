// The typed relationship graph of one side, built from the anchor extractor (anchor/extract) and a
// token pass over the same files. Code and dependency edges are oriented consumer -> provider:
//
//   calls        a function or method -> the function or method it calls
//   renders      a component -> the component it renders (<TicketCard ... />)
//   handles      an endpoint -> the handler registered for it
//   reads        an entity -> a field it reads        writes  an entity -> a field it writes
//   queries      an entity -> a table its SQL reads   updates an entity -> a table its SQL changes
//   produces     an entity -> an event it emits       consumes an entity -> an event it subscribes to
//   tests        a test case -> the entity it references
//
// so a reverse walk from a changed provider finds its callers and consumers, and a forward walk finds
// what it depends on. Event propagation (producer -> event -> consumer) is a different direction
// from code dependency and is walked explicitly (analyze.rs). Each edge carries how it was
// resolved: declared (through an import, a declaration in the same file or class, or a typed
// receiver), inferred (by a unique or ambiguous name), and the alternatives an ambiguous name had.
// What the pass could not resolve is kept as a gap on the node where it occurs, never dropped:
// computed calls, dynamic event names, unbalanced files.

use std::collections::{BTreeMap, BTreeSet};

use crate::anchor::extract::lexer::{partners, tokenize, Kind, Token};
use crate::anchor::extract::{Adapter, Entity, EntityKind};
use crate::anchor::index::Index;

/** How an edge was established
 * Variants
    - Declared - an import, a declaration in the same file or class, or a typed receiver resolves it
    - Inferred - only the name matches (unique, or one of several)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Certainty {
    Declared,
    Inferred,
}

impl Certainty {
    /** The certainty as the report writes it
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Inferred => "inferred",
        }
    }
}

/** The relation an edge stands for
 * Variants
    - Calls, Renders, Handles, Reads, Writes, Queries, Updates, Produces, Consumes, Tests
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Relation {
    Calls,
    Renders,
    Handles,
    Reads,
    Writes,
    Queries,
    Updates,
    Produces,
    Consumes,
    Tests,
}

impl Relation {
    /** The verb of the relation, consumer first ("calls", "reads")
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn verb(self) -> &'static str {
        match self {
            Self::Calls => "calls",
            Self::Renders => "renders",
            Self::Handles => "is registered with handler",
            Self::Reads => "reads",
            Self::Writes => "writes",
            Self::Queries => "queries table",
            Self::Updates => "changes table",
            Self::Produces => "emits event",
            Self::Consumes => "consumes event",
            Self::Tests => "is tested by",
        }
    }
}

/** A node: an entity, a field, a table, an event, or a file's top level
 * Fields
    - key: String - identity within the side (the entity key, "field:..", "table:..", "event:..",
      "module:PATH")
    - label: String - what people read (qualified name, "Ticket.updatedAt", "event ticket.escalated")
    - kind: String - function, method, class, endpoint, query, test, property, field, table, event,
      module
    - path: Option<String> - file
    - start_line: usize - first line (0 for a resource without a location)
    - end_line: usize - last line
    - entity: Option<usize> - position in the index's entities
*/
#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) kind: String,
    pub(crate) path: Option<String>,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) entity: Option<usize>,
}

/** An edge, consumer -> provider
 * Fields
    - from: usize - consumer node
    - to: usize - provider node
    - relation: Relation - what it stands for
    - certainty: Certainty - how it was resolved
    - path: String - file where it is written
    - line: usize - line where it is written
    - alternatives: usize - other candidates an ambiguous name had
*/
#[derive(Debug, Clone)]
pub(crate) struct Edge {
    pub(crate) from: usize,
    pub(crate) to: usize,
    pub(crate) relation: Relation,
    pub(crate) certainty: Certainty,
    pub(crate) path: String,
    pub(crate) line: usize,
    pub(crate) alternatives: usize,
}

/** Something the pass could not resolve, kept on the node where it occurs
 * Fields
    - node: usize - where (an entity, or a file's top level)
    - code: String - DYNAMIC_CALL, DYNAMIC_EVENT, PARSE_INCOMPLETE
    - message: String - in words
    - path: String - file
    - line: usize - line
*/
#[derive(Debug, Clone)]
pub(crate) struct NodeGap {
    pub(crate) node: usize,
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) path: String,
    pub(crate) line: usize,
}

/** One side's graph
 * Fields
    - nodes: Vec<Node> - nodes
    - edges: Vec<Edge> - edges
    - outgoing: Vec<Vec<usize>> - edges by consumer
    - incoming: Vec<Vec<usize>> - edges by provider
    - by_key: BTreeMap<String, usize> - node by key
    - gaps: Vec<NodeGap> - unresolved spots
    - schemas: BTreeSet<String> - tables a CREATE TABLE declares in analyzed files (lowercase)
    - events: BTreeMap<usize, Vec<(usize, String)>> - per entity node, events it emits or
      consumes with "produces"/"consumes"
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Graph {
    pub(crate) nodes: Vec<Node>,
    pub(crate) edges: Vec<Edge>,
    pub(crate) outgoing: Vec<Vec<usize>>,
    pub(crate) incoming: Vec<Vec<usize>>,
    pub(crate) by_key: BTreeMap<String, usize>,
    pub(crate) gaps: Vec<NodeGap>,
    pub(crate) schemas: BTreeSet<String>,
    pub(crate) events: BTreeMap<usize, Vec<(usize, String)>>,
}

/** What one file imports: local name -> (module identity or package, imported name)
 * Fields
    - names: BTreeMap<String, (String, String)> - local name to (module, exported name or "*")
*/
#[derive(Debug, Clone, Default)]
struct Imports {
    names: BTreeMap<String, (String, String)>,
}

/** Resolve an import specifier against the importing file, to a module identity (path without
 * extension); a package name is kept as written
 * Input
    - file: &str - importing file
    - spec: &str - the specifier ("./types", "../escalation/EscalationService", "express")
 * Output
    - String
*/
fn resolve_module(file: &str, spec: &str) -> String {
    if !spec.starts_with('.') {
        return format!("package:{spec}");
    }
    let mut parts = file.split('/').collect::<Vec<_>>();
    parts.pop();
    for piece in spec.split('/') {
        match piece {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    crate::anchor::extract::module_of(&joined)
}

/** Read a file's imports (ES imports and CommonJS requires)
 * Input
    - file: &str - path
    - tokens: &[Token] - its tokens
 * Output
    - Imports
*/
fn imports_of(file: &str, tokens: &[Token]) -> Imports {
    let mut imports = Imports::default();
    let text = |index: usize| tokens.get(index).map_or("", |token| token.text.as_str());
    let literal = |index: usize| tokens.get(index).and_then(Token::literal).map(String::from);
    let mut index = 0;
    while index < tokens.len() {
        if text(index) == "import" {
            // Find "from" and the specifier, collecting names before it
            let mut cursor = index + 1;
            let mut names = Vec::new();
            let mut default = None;
            let mut namespace = None;
            if text(cursor) == "type" {
                cursor += 1;
            }
            while cursor < tokens.len() && text(cursor) != "from" && text(cursor) != ";" {
                if tokens[cursor].kind == Kind::Str {
                    break;
                }
                if text(cursor) == "*" && text(cursor + 1) == "as" {
                    namespace = Some(text(cursor + 2).to_string());
                    cursor += 3;
                    continue;
                }
                if text(cursor) == "{" {
                    cursor += 1;
                    while cursor < tokens.len() && text(cursor) != "}" {
                        if tokens[cursor].kind == Kind::Ident
                            && text(cursor) != "type"
                            && text(cursor) != "as"
                        {
                            let exported = text(cursor).to_string();
                            if text(cursor + 1) == "as" {
                                names.push((text(cursor + 2).to_string(), exported));
                                cursor += 3;
                                continue;
                            }
                            names.push((exported.clone(), exported));
                        }
                        cursor += 1;
                    }
                } else if tokens[cursor].kind == Kind::Ident
                    && default.is_none()
                    && text(cursor) != ","
                {
                    default = Some(text(cursor).to_string());
                }
                cursor += 1;
            }
            let spec = if text(cursor) == "from" {
                literal(cursor + 1)
            } else {
                literal(cursor)
            };
            if let Some(spec) = spec {
                let module = resolve_module(file, &spec);
                for (local, exported) in names {
                    imports.names.insert(local, (module.clone(), exported));
                }
                if let Some(local) = default {
                    imports
                        .names
                        .insert(local, (module.clone(), "default".into()));
                }
                if let Some(local) = namespace {
                    imports.names.insert(local, (module.clone(), "*".into()));
                }
            }
            index = cursor + 1;
            continue;
        }
        // const X = require("m") and const { a, b } = require("m")
        if text(index) == "require" && text(index + 1) == "(" {
            if let Some(spec) = literal(index + 2) {
                let module = resolve_module(file, &spec);
                if index >= 2 && text(index - 1) == "=" {
                    if tokens[index - 2].kind == Kind::Ident {
                        imports
                            .names
                            .insert(text(index - 2).to_string(), (module, "*".into()));
                    } else if text(index - 2) == "}" {
                        let mut back = index - 2;
                        while back > 0 && text(back) != "{" {
                            if tokens[back].kind == Kind::Ident {
                                imports.names.insert(
                                    text(back).to_string(),
                                    (module.clone(), text(back).to_string()),
                                );
                            }
                            back -= 1;
                        }
                    }
                }
            }
        }
        index += 1;
    }
    imports
}

/** The declared type of a name inside a text ("service: EscalationService", "private service:
 * EscalationService", or "service = new EscalationService(...)"), for typed receivers
 * Input
    - text: &str - the text to search (a signature, or a class body)
    - name: &str - the receiver name
 * Output
    - Option<String> - the type's first identifier
*/
pub(crate) fn declared_type(text: &str, name: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut start = 0;
    while let Some(found) = text[start..].find(name) {
        let at = start + found;
        start = at + name.len();
        let before_ok = at == 0
            || !(bytes[at - 1].is_ascii_alphanumeric()
                || bytes[at - 1] == b'_'
                || bytes[at - 1] == b'.');
        if !before_ok {
            continue;
        }
        let rest = text[at + name.len()..].trim_start();
        // const controller = new TicketController(...)
        if let Some(created) = rest
            .strip_prefix('=')
            .map(str::trim_start)
            .and_then(|rest| rest.strip_prefix("new "))
        {
            let word = created
                .trim_start()
                .chars()
                .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
                .collect::<String>();
            if !word.is_empty() {
                return Some(word);
            }
            continue;
        }
        let Some(rest) = rest.strip_prefix(':').or_else(|| rest.strip_prefix("?:")) else {
            continue;
        };
        let rest = rest.trim_start();
        let rest = rest.strip_prefix("typeof ").unwrap_or(rest);
        let word = rest
            .chars()
            .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
            .collect::<String>();
        if !word.is_empty() {
            return Some(word);
        }
    }
    None
}

/** Builder state while the graph is assembled
 * Fields
    - graph: Graph - the graph so far
    - index: &Index - the side's index
    - imports: BTreeMap<String, Imports> - imports per file
    - by_name: BTreeMap<String, Vec<usize>> - callable entities (functions, methods, classes) by
      own name
*/
struct Builder<'a> {
    graph: Graph,
    index: &'a Index,
    imports: BTreeMap<String, Imports>,
    by_name: BTreeMap<String, Vec<usize>>,
}

impl Builder<'_> {
    /** The node of a key, adding it when new
     * Input
        - node: Node - the node to add
     * Output
        - usize
    */
    fn node(&mut self, node: Node) -> usize {
        if let Some(existing) = self.graph.by_key.get(&node.key) {
            return *existing;
        }
        let id = self.graph.nodes.len();
        self.graph.by_key.insert(node.key.clone(), id);
        self.graph.nodes.push(node);
        self.graph.outgoing.push(Vec::new());
        self.graph.incoming.push(Vec::new());
        id
    }

    /** Add an edge (one per consumer, provider, and relation; the first location is kept)
     * Input
        - edge: Edge - the edge
     * Output
        - None
    */
    fn edge(&mut self, edge: Edge) {
        if edge.from == edge.to && edge.relation != Relation::Calls {
            return;
        }
        let duplicate = self.graph.outgoing[edge.from].iter().any(|existing| {
            let other = &self.graph.edges[*existing];
            other.to == edge.to && other.relation == edge.relation
        });
        if duplicate {
            return;
        }
        let id = self.graph.edges.len();
        self.graph.outgoing[edge.from].push(id);
        self.graph.incoming[edge.to].push(id);
        self.graph.edges.push(edge);
    }

    /** The node of an entity
     * Input
        - position: usize - position in the index's entities
     * Output
        - usize
    */
    fn entity_node(&mut self, position: usize) -> usize {
        let entity = &self.index.entities[position];
        self.node(Node {
            key: entity.key(),
            label: entity.qualified.clone(),
            kind: entity.kind.name().into(),
            path: Some(entity.path.clone()),
            start_line: entity.start_line,
            end_line: entity.end_line,
            entity: Some(position),
        })
    }

    /** The innermost callable entity (function, method, endpoint) of a file holding a byte offset,
     * or the file's top level
     * Input
        - path: &str - file
        - offset: usize - byte offset
        - line: usize - line (for entities without byte spans)
     * Output
        - usize - the node
    */
    fn holder(&mut self, path: &str, offset: usize, line: usize) -> usize {
        let found = self
            .index
            .entities
            .iter()
            .enumerate()
            .filter(|(_, entity)| entity.path == path)
            .filter(|(_, entity)| {
                matches!(
                    entity.kind,
                    EntityKind::Function | EntityKind::Method | EntityKind::Endpoint
                )
            })
            .filter(|(_, entity)| {
                if entity.end_byte > entity.start_byte {
                    entity.start_byte <= offset && offset < entity.end_byte
                } else {
                    entity.contains_line(line)
                }
            })
            .min_by_key(|(_, entity)| (entity.height(), std::cmp::Reverse(entity.start_line)))
            .map(|(position, _)| position);
        match found {
            Some(position) => self.entity_node(position),
            None => self.node(Node {
                key: format!("module:{path}"),
                label: format!("{path} (top level)"),
                kind: "module".into(),
                path: Some(path.into()),
                start_line: 1,
                end_line: 1,
                entity: None,
            }),
        }
    }

    /** Resolve a call written in an entity to the entities it may reach
     * Input
        - caller: &Entity - the calling entity
        - value: &str - the call as the extractor wrote it ("service.canEscalate", "canEscalate")
     * Output
        - Vec<(usize, Certainty, usize)> - (entity position, certainty, alternatives)
    */
    fn resolve_call(&self, caller: &Entity, value: &str) -> Vec<(usize, Certainty, usize)> {
        let segments = value.split('.').collect::<Vec<_>>();
        let last = segments.last().copied().unwrap_or(value);
        let base = if segments.len() > 1 {
            Some(segments[0])
        } else {
            None
        };
        let candidates = self
            .by_name
            .get(last)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|position| {
                let entity = &self.index.entities[*position];
                entity.kind != EntityKind::Test && entity.key() != caller.key()
                    || (entity.key() == caller.key() && base.is_none())
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return Vec::new();
        }
        let imports = self.imports.get(&caller.path);
        let entity = |position: usize| &self.index.entities[position];
        // 1. Declared: same file (a bare call), the same class (this.x stripped by the extractor),
        // an imported name, or a typed receiver whose type is imported or declared here
        let mut declared = Vec::new();
        for position in &candidates {
            let candidate = entity(*position);
            let same_file = candidate.path == caller.path;
            let same_class =
                candidate.enclosing.is_some() && candidate.enclosing == caller.enclosing;
            let ok = match base {
                None => {
                    (same_file && (candidate.enclosing.is_none() || same_class))
                        || imports.is_some_and(|imports| {
                            imports
                                .names
                                .get(last)
                                .is_some_and(|(module, _)| *module == candidate.module)
                        })
                }
                Some(base) => {
                    let through_import = imports.is_some_and(|imports| {
                        imports.names.get(base).is_some_and(|(module, exported)| {
                            *module == candidate.module
                                && (exported == "*"
                                    || exported == "default"
                                    || candidate.enclosing.as_deref() == Some(exported.as_str())
                                    || candidate.qualified.starts_with(&format!("{exported}.")))
                        })
                    });
                    let typed = self.receiver_type(caller, base).is_some_and(|kind| {
                        candidate.enclosing.as_deref() == Some(kind.as_str())
                            && (candidate.path == caller.path
                                || imports.is_some_and(|imports| {
                                    imports
                                        .names
                                        .get(&kind)
                                        .is_some_and(|(module, _)| *module == candidate.module)
                                }))
                    });
                    let object_member = candidate.qualified == value;
                    through_import
                        || typed
                        || (same_file && object_member)
                        || (same_class && base == "this")
                }
            };
            if ok {
                declared.push(*position);
            }
        }
        if !declared.is_empty() {
            let alternatives = declared.len() - 1;
            return declared
                .into_iter()
                .map(|position| (position, Certainty::Declared, alternatives))
                .collect();
        }
        // 2. Inferred by name. A bare call that names nothing in this file or its imports is most
        // likely a global or a local callback; only member calls and unique names are kept
        let methods = candidates
            .iter()
            .copied()
            .filter(|position| base.is_some() || entity(*position).enclosing.is_none())
            .collect::<Vec<_>>();
        let alternatives = methods.len().saturating_sub(1);
        methods
            .into_iter()
            .map(|position| (position, Certainty::Inferred, alternatives))
            .collect()
    }

    /** The declared type of a receiver name used in an entity: its own signature, then the class or
     * file text around it (constructor parameters, fields)
     * Input
        - caller: &Entity - the entity
        - base: &str - the receiver
     * Output
        - Option<String>
    */
    fn receiver_type(&self, caller: &Entity, base: &str) -> Option<String> {
        declared_type(&caller.signature, base).or_else(|| {
            let text = self.index.texts.get(&caller.path)?;
            declared_type(text, base)
        })
    }

    /** The node of a field a read or write names ("ticket.createdAt" in canEscalate(ticket:
     * Ticket) is Ticket.createdAt when the interface declares it)
     * Input
        - owner: &Entity - the entity that reads or writes
        - value: &str - the field path as written
     * Output
        - (usize, Certainty) - the field node and how it was resolved
    */
    fn field_node(&mut self, owner: &Entity, value: &str) -> (usize, Certainty) {
        let (base, rest) = value.split_once('.').unwrap_or((value, ""));
        let typed = self
            .receiver_type(owner, base)
            .map(|kind| format!("{kind}.{rest}"));
        let direct = value.to_string();
        let lookup = |qualified: &str| {
            self.index.entities.iter().position(|entity| {
                entity.kind == EntityKind::Property && entity.qualified == qualified
            })
        };
        if let Some(position) = typed
            .as_deref()
            .and_then(lookup)
            .or_else(|| lookup(&direct))
        {
            let node = self.entity_node(position);
            self.graph.nodes[node].kind = "field".into();
            return (node, Certainty::Declared);
        }
        let label = typed.unwrap_or(direct);
        let node = self.node(Node {
            key: format!("field:{label}"),
            label,
            kind: "field".into(),
            path: None,
            start_line: 0,
            end_line: 0,
            entity: None,
        });
        (node, Certainty::Inferred)
    }

    /** Resolve a component or handler name used in a file to an entity
     * Input
        - path: &str - the file using it
        - name: &str - the name
     * Output
        - Option<(usize, Certainty)>
    */
    fn resolve_name(&self, path: &str, name: &str) -> Option<(usize, Certainty)> {
        let candidates = self.by_name.get(name)?;
        let imports = self.imports.get(path);
        let declared = candidates.iter().copied().find(|position| {
            let entity = &self.index.entities[*position];
            entity.path == path
                || imports.is_some_and(|imports| {
                    imports
                        .names
                        .get(name)
                        .is_some_and(|(module, _)| *module == entity.module)
                })
        });
        match declared {
            Some(position) => Some((position, Certainty::Declared)),
            None if candidates.len() == 1 => Some((candidates[0], Certainty::Inferred)),
            None => None,
        }
    }
}

/** Methods whose first argument names an event that is emitted */
const EMITTERS: &[&str] = &["emit", "publish", "dispatch", "trigger"];

/** Methods whose first argument names an event that is consumed */
const LISTENERS: &[&str] = &["on", "once", "subscribe", "addListener", "addEventListener"];

/** Tokens after which '<' opens a JSX element rather than a comparison */
const JSX_OPENERS: &[&str] = &[
    "(", "return", ">", "}", "=>", "?", ":", ",", "=", "{", "&&", "||", "[",
];

/** Build one side's graph
 * Input
    - index: &Index - the side's index (entities, references, contents)
    - extra: &BTreeMap<String, String> - other contents of the side (SQL files, for schemas)
 * Output
    - Graph
*/
pub(crate) fn build(index: &Index, extra: &BTreeMap<String, String>) -> Graph {
    let mut builder = Builder {
        graph: Graph::default(),
        index,
        imports: BTreeMap::new(),
        by_name: BTreeMap::new(),
    };
    let mut tokens_of = BTreeMap::new();
    for (path, text) in &index.texts {
        if crate::anchor::extract::typescript::TypeScript.supports(path) {
            let tokens = tokenize(text);
            builder
                .imports
                .insert(path.clone(), imports_of(path, &tokens));
            tokens_of.insert(path.clone(), tokens);
        }
    }
    for (position, entity) in index.entities.iter().enumerate() {
        if matches!(
            entity.kind,
            EntityKind::Function | EntityKind::Method | EntityKind::Class
        ) {
            builder
                .by_name
                .entry(entity.name.clone())
                .or_default()
                .push(position);
        }
    }
    // Every callable, endpoint, query, and test is a node, so isolated code is still found
    for (position, entity) in index.entities.iter().enumerate() {
        if !matches!(entity.kind, EntityKind::Object | EntityKind::Property) {
            builder.entity_node(position);
        }
    }
    for (position, entity) in index.entities.iter().enumerate() {
        match entity.kind {
            EntityKind::Function | EntityKind::Method | EntityKind::Endpoint => {
                let from = builder.entity_node(position);
                for fact in &entity.facts {
                    match fact.kind.as_str() {
                        "calls" | "handler" => {
                            let relation = if fact.kind == "handler"
                                || entity.kind == EntityKind::Endpoint && fact.kind == "handler"
                            {
                                Relation::Handles
                            } else {
                                Relation::Calls
                            };
                            for (target, certainty, alternatives) in
                                builder.resolve_call(entity, &fact.value)
                            {
                                let to = builder.entity_node(target);
                                builder.edge(Edge {
                                    from,
                                    to,
                                    relation,
                                    certainty: if fact.resolution
                                        == crate::anchor::extract::Resolution::Resolved
                                    {
                                        certainty
                                    } else {
                                        Certainty::Inferred
                                    },
                                    path: fact.span.path.clone(),
                                    line: fact.span.start_line,
                                    alternatives,
                                });
                            }
                        }
                        "reads" | "writes" => {
                            let (to, certainty) = builder.field_node(entity, &fact.value);
                            builder.edge(Edge {
                                from,
                                to,
                                relation: if fact.kind == "reads" {
                                    Relation::Reads
                                } else {
                                    Relation::Writes
                                },
                                certainty,
                                path: fact.span.path.clone(),
                                line: fact.span.start_line,
                                alternatives: 0,
                            });
                        }
                        _ => {}
                    }
                }
            }
            EntityKind::Query => {
                let Some(shape) = &entity.sql else { continue };
                let from = match entity.enclosing.as_deref().and_then(|qualified| {
                    index.entities.iter().position(|other| {
                        other.path == entity.path
                            && other.qualified == qualified
                            && matches!(
                                other.kind,
                                EntityKind::Function | EntityKind::Method | EntityKind::Endpoint
                            )
                    })
                }) {
                    Some(owner) => builder.entity_node(owner),
                    None => builder.entity_node(position),
                };
                let relation = if matches!(shape.operation.as_str(), "SELECT" | "WITH") {
                    Relation::Queries
                } else {
                    Relation::Updates
                };
                for table in &shape.tables {
                    let to = builder.node(Node {
                        key: format!("table:{}", table.to_ascii_lowercase()),
                        label: format!("table {table}"),
                        kind: "table".into(),
                        path: None,
                        start_line: 0,
                        end_line: 0,
                        entity: None,
                    });
                    builder.edge(Edge {
                        from,
                        to,
                        relation,
                        certainty: if shape.dynamic {
                            Certainty::Inferred
                        } else {
                            Certainty::Declared
                        },
                        path: entity.path.clone(),
                        line: entity.start_line,
                        alternatives: 0,
                    });
                }
            }
            EntityKind::Test => {
                let from = builder.entity_node(position);
                let names = entity
                    .facts
                    .iter()
                    .filter(|fact| fact.kind == "references")
                    .map(|fact| fact.value.clone())
                    .collect::<BTreeSet<_>>();
                for name in names {
                    let Some(targets) = builder.by_name.get(&name).cloned() else {
                        continue;
                    };
                    let imports = builder
                        .imports
                        .get(&entity.path)
                        .cloned()
                        .unwrap_or_default();
                    for target in targets {
                        let candidate = &index.entities[target];
                        if candidate.kind == EntityKind::Class {
                            continue;
                        }
                        let declared = imports.names.values().any(|(module, exported)| {
                            *module == candidate.module
                                && (candidate.enclosing.as_deref() == Some(exported.as_str())
                                    || *exported == candidate.name
                                    || exported == "*")
                        });
                        let to = builder.entity_node(target);
                        builder.edge(Edge {
                            from,
                            to,
                            relation: Relation::Tests,
                            certainty: if declared {
                                Certainty::Declared
                            } else {
                                Certainty::Inferred
                            },
                            path: entity.path.clone(),
                            line: entity.start_line,
                            alternatives: 0,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    // The token pass: events, rendered components, computed calls, unbalanced files
    for (path, tokens) in &tokens_of {
        let pairs = partners(tokens);
        let unbalanced = tokens
            .iter()
            .zip(pairs.iter())
            .filter(|(token, partner)| {
                matches!(token.text.as_str(), "(" | "{" | "[" | ")" | "}" | "]")
                    && token.kind == Kind::Punct
                    && partner.is_none()
            })
            .map(|(token, _)| token.line)
            .collect::<Vec<_>>();
        if let Some(line) = unbalanced.first() {
            let node = builder.holder(
                path,
                tokens
                    .iter()
                    .find(|token| token.line == *line)
                    .map_or(0, |token| token.start),
                *line,
            );
            builder.graph.gaps.push(NodeGap {
                node,
                code: "PARSE_INCOMPLETE".into(),
                message: format!("{path} has {} unbalanced bracket(s) from line {line}; entities after it may be missing", unbalanced.len()),
                path: path.clone(),
                line: *line,
            });
        }
        let text = |index: usize| tokens.get(index).map_or("", |token| token.text.as_str());
        for (index, token) in tokens.iter().enumerate() {
            // Events: X.emit("name") and X.on("name", handler)
            if token.kind == Kind::Ident
                && index > 0
                && text(index - 1) == "."
                && text(index + 1) == "("
            {
                let emits = EMITTERS.contains(&token.text.as_str());
                let listens = LISTENERS.contains(&token.text.as_str());
                if emits || listens {
                    let holder = builder.holder(path, token.start, token.line);
                    match tokens.get(index + 2) {
                        Some(argument) if argument.kind == Kind::Str => {
                            let name = argument.literal().unwrap_or_default().to_string();
                            let event = builder.node(Node {
                                key: format!("event:{name}"),
                                label: format!("event {name}"),
                                kind: "event".into(),
                                path: None,
                                start_line: 0,
                                end_line: 0,
                                entity: None,
                            });
                            let consumer = if listens
                                && text(index + 3) == ","
                                && tokens
                                    .get(index + 4)
                                    .is_some_and(|handler| handler.kind == Kind::Ident)
                                && text(index + 5) != "("
                                && text(index + 5) != "."
                            {
                                builder
                                    .resolve_name(path, text(index + 4))
                                    .map_or(holder, |(position, _)| builder.entity_node(position))
                            } else {
                                holder
                            };
                            let (from, relation) = if emits {
                                (holder, Relation::Produces)
                            } else {
                                (consumer, Relation::Consumes)
                            };
                            builder.edge(Edge {
                                from,
                                to: event,
                                relation,
                                certainty: Certainty::Declared,
                                path: path.clone(),
                                line: token.line,
                                alternatives: 0,
                            });
                            builder
                                .graph
                                .events
                                .entry(from)
                                .or_default()
                                .push((event, if emits { "produces" } else { "consumes" }.into()));
                        }
                        Some(argument)
                            if argument.kind == Kind::Template || argument.kind == Kind::Ident =>
                        {
                            builder.graph.gaps.push(NodeGap {
                                node: holder,
                                code: "DYNAMIC_EVENT".into(),
                                message: format!("{} names its event at run time ({path}:{}), so its consumers cannot be listed", token.text, token.line),
                                path: path.clone(),
                                line: token.line,
                            });
                        }
                        _ => {}
                    }
                }
            }
            // Rendered components: <TicketCard ...>
            if token.text == "<" && token.kind == Kind::Punct {
                let opens = index == 0 || JSX_OPENERS.contains(&text(index - 1));
                if let Some(next) = tokens.get(index + 1) {
                    let capital = next
                        .text
                        .chars()
                        .next()
                        .is_some_and(|character| character.is_ascii_uppercase());
                    if opens && next.kind == Kind::Ident && capital {
                        if let Some((target, certainty)) = builder.resolve_name(path, &next.text) {
                            let holder = builder.holder(path, token.start, token.line);
                            let to = builder.entity_node(target);
                            builder.edge(Edge {
                                from: holder,
                                to,
                                relation: Relation::Renders,
                                certainty,
                                path: path.clone(),
                                line: token.line,
                                alternatives: 0,
                            });
                        }
                    }
                }
            }
            // Computed calls: obj[name](...)
            if token.text == "]" && text(index + 1) == "(" {
                let holder = builder.holder(path, token.start, token.line);
                builder.graph.gaps.push(NodeGap {
                    node: holder,
                    code: "DYNAMIC_CALL".into(),
                    message: format!(
                        "a computed call at {path}:{} may reach code this analysis cannot name",
                        token.line
                    ),
                    path: path.clone(),
                    line: token.line,
                });
            }
        }
    }
    // Declared schemas: CREATE TABLE in SQL files and in string literals of analyzed code
    for text in index.texts.values().chain(extra.values()) {
        let lower = text.to_ascii_lowercase();
        let mut start = 0;
        while let Some(found) = lower[start..].find("create table") {
            let at = start + found + "create table".len();
            start = at;
            let rest = lower[at..].trim_start();
            let rest = rest
                .strip_prefix("if not exists")
                .map_or(rest, str::trim_start);
            let name = rest
                .chars()
                .take_while(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '"')
                })
                .collect::<String>()
                .replace('"', "");
            if !name.is_empty() {
                let short = name.rsplit('.').next().unwrap_or(&name).to_string();
                builder.graph.schemas.insert(short);
            }
        }
    }
    builder.graph
}

impl Graph {
    /** The node of an entity key
     * Input
        - key: &str - entity key
     * Output
        - Option<usize>
    */
    pub(crate) fn find(&self, key: &str) -> Option<usize> {
        self.by_key.get(key).copied()
    }

    /** Count the arguments of the first call to a name on a line of a text (top-level commas
     * between its parentheses)
     * Input
        - text: &str - the file
        - line: usize - 1-based line
        - name: &str - callee's own name
     * Output
        - Option<usize>, None when no call to it is on the line
    */
    pub(crate) fn arguments_at(text: &str, line: usize, name: &str) -> Option<usize> {
        let tokens = tokenize(text);
        let pairs = partners(&tokens);
        let at = tokens.iter().enumerate().position(|(index, token)| {
            token.line == line
                && token.text == name
                && tokens.get(index + 1).is_some_and(|next| next.text == "(")
        })?;
        let open = at + 1;
        let close = pairs.get(open).copied().flatten()?;
        if close == open + 1 {
            return Some(0);
        }
        let mut depth = 0usize;
        let mut count = 1;
        for token in &tokens[open + 1..close] {
            match token.text.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                "," if depth == 0 && token.kind == Kind::Punct => count += 1,
                _ => {}
            }
        }
        Some(count)
    }
}
