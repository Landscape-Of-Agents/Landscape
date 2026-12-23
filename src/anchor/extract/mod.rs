// Extraction: the code entities an anchor can bind to, and the facts about them the analyzer can
// cite. Every language plugs in through one adapter interface (Adapter); the adapters shipped are
//
//   typescript - TypeScript and JavaScript: functions, class methods, classes, object literals and
//                interfaces with their properties (nested fields included), Express-style routes,
//                parameterized SQL inside calls, and test cases (it/test)
//   sql        - standalone .sql files, one entity per statement
//   lexical    - every other language the flow index understands (Python, Rust, Go, Java, ...):
//                functions and methods only, through governance::flows, with partial facts
//
// Facts are only what a token span supports: each carries its kind, its value, and the exact lines
// it was read from. Literal values of queries are never kept; a query whose text is built at run
// time is reported as dynamic, with its targets marked uncertain.

pub(crate) mod lexer;
pub(crate) mod sql;
pub(crate) mod typescript;

use serde::{Deserialize, Serialize};

use crate::trust::crypto::digest;

/** Version of the extraction rules; part of every cache key and binding */
pub(crate) const ANALYZER_VERSION: &str = "anchor-analyzer/1";

/** What kind of code entity an anchor binds to
 * Variants
    - Function - a free function (declaration, arrow, or function expression)
    - Method - a method of a class or object
    - Class - a class
    - Object - an object literal, interface, or object type declaration
    - Property - a property or field of a class, object, or interface (nested fields included)
    - Endpoint - an HTTP route registration
    - Query - an SQL statement (in code or in a .sql file)
    - Test - a test case
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum EntityKind {
    Function,
    Method,
    Class,
    Object,
    Property,
    Endpoint,
    Query,
    Test,
}

impl EntityKind {
    /** The kind's name, as written in AgentScript and messages
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Class => "class",
            Self::Object => "object",
            Self::Property => "property",
            Self::Endpoint => "endpoint",
            Self::Query => "query",
            Self::Test => "test",
        }
    }
}

/** Lines a fact or entity was read from
 * Fields
    - path: String - repository-relative file
    - start_line: usize - first line (1-based)
    - end_line: usize - last line
*/
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct Span {
    pub(crate) path: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
}

/** How well a fact is established
 * Variants
    - Resolved - the analyzer read it from the code exactly
    - Partial - part of it is known (a query built at run time, an ambiguous call)
    - Unresolved - it could not be established (a test named but not found)
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum Resolution {
    Resolved,
    Partial,
    Unresolved,
}

/** One fact the analyzer extracted about an entity
 * Fields
    - kind: String - reads, writes, calls, side_effect, param, returns, table, route, handler,
      references, dialect, operation, parameter
    - value: String - what, such as "ticket.createdAt"
    - span: Span - where it was read
    - resolution: Resolution - how well it is established
    - note: Option<String> - why it is partial or unresolved
*/
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct Fact {
    pub(crate) kind: String,
    pub(crate) value: String,
    pub(crate) span: Span,
    pub(crate) resolution: Resolution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
}

/** An HTTP route registration
 * Fields
    - verb: String - normalized verb (GET, POST, ...)
    - route: String - normalized route ("/tickets/{id}/escalate")
    - handler: Option<String> - the handler symbol, None for an inline handler
    - framework: String - the convention recognized ("express")
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Route {
    pub(crate) verb: String,
    pub(crate) route: String,
    pub(crate) handler: Option<String>,
    pub(crate) framework: String,
}

/** The shape of an SQL statement, without its literal values
 * Fields
    - dialect: String - postgresql ($1 parameters), generic (?), or named (:name)
    - operation: String - SELECT, INSERT, UPDATE, DELETE, or WITH
    - tables: Vec<String> - statically named tables, in order of appearance
    - parameters: Vec<String> - parameter placeholders in order ("$1", "?#1", ":id")
    - dynamic: bool - the text is composed at run time, so its targets are uncertain
    - uncertainty: Option<String> - what is not known
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SqlShape {
    pub(crate) dialect: String,
    pub(crate) operation: String,
    pub(crate) tables: Vec<String>,
    pub(crate) parameters: Vec<String>,
    pub(crate) dynamic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) uncertainty: Option<String>,
}

/** A code entity found in a file
 * Fields
    - language: String - adapter language (typescript, sql, python, ...)
    - kind: EntityKind - what it is
    - path: String - repository-relative file
    - module: String - the file without its extension, the module identity
    - name: String - its own name ("canEscalate", "POST /tickets/{id}", "statement 2")
    - qualified: String - name within its module ("EscalationService.canEscalate")
    - enclosing: Option<String> - qualified name of the entity it is declared in
    - overload: u32 - position among entities with the same qualified name in the module
    - signature: String - declared shape ("canEscalate(ticket: Ticket, now: Date): boolean")
    - overloads: Vec<String> - bodiless overload signatures declared before it (TypeScript)
    - start_line, end_line: usize - lines (1-based, inclusive)
    - start_byte, end_byte: usize - byte span
    - syntax_fingerprint: String - digest of its tokens, ignoring comments, whitespace,
      semicolons, trailing commas, and quote style (unchanged by a formatter)
    - shape_fingerprint: String - the same without its own name (equal after a rename)
    - source_digest: String - digest of its exact source (line endings normalized)
    - params: Vec<String> - parameter names
    - facts: Vec<Fact> - what the analyzer read about it
    - route: Option<Route> - for an endpoint
    - sql: Option<SqlShape> - for a query
    - analyzer: String - adapter and ANALYZER_VERSION
*/
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entity {
    pub(crate) language: String,
    pub(crate) kind: EntityKind,
    pub(crate) path: String,
    pub(crate) module: String,
    pub(crate) name: String,
    pub(crate) qualified: String,
    pub(crate) enclosing: Option<String>,
    pub(crate) overload: u32,
    pub(crate) signature: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) overloads: Vec<String>,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) syntax_fingerprint: String,
    pub(crate) shape_fingerprint: String,
    pub(crate) source_digest: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) params: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) facts: Vec<Fact>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) route: Option<Route>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sql: Option<SqlShape>,
    pub(crate) analyzer: String,
}

impl Entity {
    /** The entity's locator key, unique within one index: path, kind, qualified name, overload
     * Input
        - None (uses self)
     * Output
        - String such as "src/a.ts#method#EscalationService.canEscalate#0"
    */
    pub(crate) fn key(&self) -> String {
        format!(
            "{}#{}#{}#{}",
            self.path,
            self.kind.name(),
            self.qualified,
            self.overload
        )
    }

    /** Report whether a 1-based line lies inside the entity
     * Input
        - line: usize - line
     * Output
        - bool
    */
    pub(crate) fn contains_line(&self, line: usize) -> bool {
        line >= self.start_line && line <= self.end_line
    }

    /** Number of lines the entity spans (for choosing the smallest one at a cursor)
     * Input
        - None (uses self)
     * Output
        - usize
    */
    pub(crate) fn height(&self) -> usize {
        self.end_line.saturating_sub(self.start_line) + 1
    }
}

/** Everything one adapter extracted from one file
 * Fields
    - entities: Vec<Entity> - entities in source order
    - references: Vec<(String, Span)> - identifiers used (name and where), for 'where used'
*/
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Extraction {
    pub(crate) entities: Vec<Entity>,
    pub(crate) references: Vec<(String, Span)>,
}

/** A language adapter: one implementation per language family, all producing the same Entity
 * and Fact shapes, so the resolver and every client stay language-neutral
 */
pub(crate) trait Adapter {
    /** The adapter's name, recorded in each entity's analyzer field
     * Input
        - None (uses self)
     * Output
        - &'static str
    */
    fn name(&self) -> &'static str;

    /** Report whether the adapter reads a file
     * Input
        - path: &str - repository-relative path
     * Output
        - bool
    */
    fn supports(&self, path: &str) -> bool;

    /** Extract the entities and references of a file
     * Input
        - path: &str - repository-relative path
        - text: &str - content
     * Output
        - Extraction
    */
    fn extract(&self, path: &str, text: &str) -> Extraction;
}

/** The lexical adapter: functions and methods of every language the flow index supports, through
 * governance::flows, for repositories whose established language has no richer adapter yet
 * Fields
    - None
*/
pub(crate) struct Lexical;

impl Adapter for Lexical {
    /** The adapter's name
     * Input
        - None
     * Output
        - &'static str
    */
    fn name(&self) -> &'static str {
        "lexical"
    }

    /** Report whether the flow index reads the file and no richer adapter does
     * Input
        - path: &str - path
     * Output
        - bool
    */
    fn supports(&self, path: &str) -> bool {
        crate::governance::flows::supported(path) && !typescript::TypeScript.supports(path)
    }

    /** Extract functions and methods, with calls as partial facts (the lexical index does not
     * resolve symbols)
     * Input
        - path: &str - path
        - text: &str - content
     * Output
        - Extraction
    */
    fn extract(&self, path: &str, text: &str) -> Extraction {
        let lines = text.lines().collect::<Vec<_>>();
        let mut extraction = Extraction::default();
        let mut seen = std::collections::BTreeMap::<String, u32>::new();
        for definition in crate::governance::flows::definitions(path, text).unwrap_or_default() {
            let start = definition.start_line.saturating_sub(1);
            let end = definition.end_line.min(lines.len());
            let body = lines.get(start..end).unwrap_or_default().join("\n");
            let squeezed = body.split_whitespace().collect::<Vec<_>>().join(" ");
            let header = lines.get(start).map_or("", |line| line.trim()).to_string();
            let overload = seen.entry(definition.qualified.clone()).or_insert(0);
            let enclosing = definition
                .qualified
                .rsplit_once('.')
                .map(|(owner, _)| owner.to_string());
            let span = Span {
                path: path.into(),
                start_line: definition.start_line,
                end_line: definition.end_line,
            };
            extraction.entities.push(Entity {
                language: language_of(path),
                kind: if enclosing.is_some() {
                    EntityKind::Method
                } else {
                    EntityKind::Function
                },
                path: path.into(),
                module: module_of(path),
                name: definition.name.clone(),
                qualified: definition.qualified.clone(),
                enclosing,
                overload: *overload,
                signature: header.trim_end_matches(['{', ':']).trim().to_string(),
                overloads: Vec::new(),
                start_line: definition.start_line,
                end_line: definition.end_line,
                start_byte: 0,
                end_byte: 0,
                syntax_fingerprint: digest("anchor/syntax/v1", &[squeezed.as_bytes()]),
                shape_fingerprint: digest(
                    "anchor/shape/v1",
                    &[squeezed.replace(&definition.name, "_").as_bytes()],
                ),
                source_digest: source_digest(&body),
                params: Vec::new(),
                facts: definition
                    .calls
                    .iter()
                    .map(|call| Fact {
                        kind: "calls".into(),
                        value: call.clone(),
                        span: span.clone(),
                        resolution: Resolution::Partial,
                        note: Some("lexical analysis: the callee is not resolved".into()),
                    })
                    .collect(),
                route: None,
                sql: None,
                analyzer: format!("lexical/{ANALYZER_VERSION}"),
            });
            *overload += 1;
        }
        extraction
    }
}

/** Every adapter, most specific first */
pub(crate) fn adapters() -> Vec<Box<dyn Adapter>> {
    vec![
        Box::new(typescript::TypeScript),
        Box::new(sql::Sql),
        Box::new(Lexical),
    ]
}

/** Extract a file with the first adapter that supports it
 * Input
    - path: &str - repository-relative path
    - text: &str - content
 * Output
    - Option<Extraction>, None when no adapter reads the file
*/
pub(crate) fn extract(path: &str, text: &str) -> Option<Extraction> {
    adapters()
        .into_iter()
        .find(|adapter| adapter.supports(path))
        .map(|adapter| adapter.extract(path, text))
}

/** Report whether any adapter reads a file
 * Input
    - path: &str - repository-relative path
 * Output
    - bool
*/
pub(crate) fn supported(path: &str) -> bool {
    adapters().iter().any(|adapter| adapter.supports(path))
}

/** The module identity of a file: its path without the extension
 * Input
    - path: &str - repository-relative path
 * Output
    - String
*/
pub(crate) fn module_of(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((stem, _)) if !stem.ends_with('/') && !stem.is_empty() => stem.to_string(),
        _ => path.to_string(),
    }
}

/** The language name of a file, from the selection comment adapters
 * Input
    - path: &str - repository-relative path
 * Output
    - String
*/
pub(crate) fn language_of(path: &str) -> String {
    crate::selection::anchors::language_for(path).map_or_else(
        || "unknown".to_string(),
        |language| language.name.to_string(),
    )
}

/** Digest exact source text, line endings normalized
 * Input
    - text: &str - source
 * Output
    - String of 128 hex characters
*/
pub(crate) fn source_digest(text: &str) -> String {
    digest("anchor/source/v1", &[text.replace("\r\n", "\n").as_bytes()])
}

/** Report whether a path looks like a test file
 * Input
    - path: &str - repository-relative path
 * Output
    - bool
*/
pub(crate) fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or(&lower);
    lower.starts_with("test/")
        || lower.starts_with("tests/")
        || lower.contains("/test/")
        || lower.contains("/tests/")
        || lower.contains("__tests__/")
        || file.contains(".test.")
        || file.contains(".spec.")
        || file.starts_with("test_")
        || file.contains("_test.")
}
