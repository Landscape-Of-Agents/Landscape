// The TypeScript and JavaScript adapter. A structural pass over the tokens (lexer.rs) finds the
// declarations an anchor can bind to:
//
//   function NAME(...) {...}, const NAME = (...) => ..., const NAME = function (...) {...}
//   class NAME { method(...) {...}; field: T = ...; arrow = (...) => ... }   (overload signatures kept)
//   const NAME = { key: value, nested: { field: ... }, method() {...} }       (nested fields qualified)
//   interface NAME { field: T; nested: { field: T }; method(...): T }   type NAME = { ... }
//
// and a second pass finds Express-style route registrations (ROUTER.get('/path', ..., handler) on a
// router made by express() or Router(), or named app/router), SQL text inside string and template
// literals (a template with ${...} or a '+' concatenation is dynamic), and test cases (it/test) in
// test files. Function bodies are read with a scope stack, so a parameter shadowed by a local
// declaration is not mistaken for the parameter: reads and writes are attributed to a parameter
// (or to 'this') only while its name is not redeclared in an enclosing block.

use std::collections::{BTreeMap, BTreeSet};

use super::lexer::{partners, tokenize, Kind, Token};
use super::sql;
use super::{
    is_test_path, language_of, module_of, source_digest, Adapter, Entity, EntityKind, Extraction,
    Fact, Resolution, Route, Span, ANALYZER_VERSION,
};
use crate::trust::crypto::digest;

/** Words that end an identifier's role as a call target or base */
const KEYWORDS: &[&str] = &[
    "if",
    "for",
    "while",
    "switch",
    "catch",
    "return",
    "typeof",
    "instanceof",
    "new",
    "await",
    "yield",
    "throw",
    "do",
    "else",
    "case",
    "function",
    "class",
    "const",
    "let",
    "var",
    "in",
    "of",
    "delete",
    "void",
    "super",
    "import",
    "export",
    "from",
    "as",
    "default",
    "try",
    "finally",
    "with",
    "async",
    "static",
    "get",
    "set",
    "extends",
    "implements",
    "interface",
    "type",
    "enum",
    "public",
    "private",
    "protected",
    "readonly",
    "declare",
    "abstract",
    "true",
    "false",
    "null",
    "undefined",
    "this",
];

/** Member modifiers skipped before a class member's name */
const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "static",
    "readonly",
    "async",
    "abstract",
    "override",
    "declare",
    "accessor",
    "export",
    "default",
];

/** Method names whose calls are inferred to have side effects (named, not proven) */
const EFFECTFUL: &[&str] = &[
    "query",
    "execute",
    "exec",
    "insert",
    "update",
    "delete",
    "save",
    "emit",
    "send",
    "publish",
    "write",
    "writeFile",
    "fetch",
    "post",
    "put",
    "patch",
    "remove",
    "destroy",
    "create",
    "enqueue",
    "dispatch",
    "notify",
];

/** HTTP verbs of route registrations */
const VERBS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "options", "head", "all",
];

/** The TypeScript and JavaScript adapter
 * Fields
    - None
*/
pub(crate) struct TypeScript;

impl Adapter for TypeScript {
    /** The adapter's name
     * Input
        - None
     * Output
        - &'static str
    */
    fn name(&self) -> &'static str {
        "typescript"
    }

    /** Report whether the file is TypeScript or JavaScript
     * Input
        - path: &str - path
     * Output
        - bool
    */
    fn supports(&self, path: &str) -> bool {
        let lower = path.to_ascii_lowercase();
        [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"]
            .iter()
            .any(|extension| lower.ends_with(extension))
            && !lower.ends_with(".d.ts")
    }

    /** Extract the file's entities and references
     * Input
        - path: &str - path
        - text: &str - content
     * Output
        - Extraction
    */
    fn extract(&self, path: &str, text: &str) -> Extraction {
        let tokens = tokenize(text);
        let partner = partners(&tokens);
        let mut parser = Parser {
            path,
            text,
            tokens: &tokens,
            partner: &partner,
            entities: Vec::new(),
            ordinals: BTreeMap::new(),
            routers: BTreeSet::new(),
            pending_overloads: BTreeMap::new(),
        };
        parser.statements(0, tokens.len(), &Container::Module);
        parser.routes();
        parser.queries();
        if is_test_path(path) {
            parser.tests();
        }
        let mut entities = parser.entities;
        entities.sort_by(|left, right| {
            (
                left.start_byte,
                std::cmp::Reverse(left.end_byte),
                left.qualified.clone(),
            )
                .cmp(&(
                    right.start_byte,
                    std::cmp::Reverse(right.end_byte),
                    right.qualified.clone(),
                ))
        });
        Extraction {
            entities,
            references: references(path, &tokens),
        }
    }
}

/** Where a declaration is written
 * Variants
    - Module - at the top of the file
    - Function(qualified) - inside a function body
    - Class(qualified) - inside a class body
*/
#[derive(Debug, Clone, PartialEq, Eq)]
enum Container {
    Module,
    Function(String),
    Class(String),
}

impl Container {
    /** The qualified name a declaration in this container is prefixed with
     * Input
        - None (uses self)
     * Output
        - Option<&str>
    */
    fn prefix(&self) -> Option<&str> {
        match self {
            Self::Module => None,
            Self::Function(name) | Self::Class(name) => Some(name),
        }
    }
}

/** A function's parameters and body, read from its header
 * Fields
    - params: Vec<String> - parameter names
    - params_text: String - the parameter list as written (whitespace squeezed)
    - returns: Option<String> - the declared return type
    - body: Option<(usize, usize)> - first and last token of the body (braces or expression)
    - end: usize - last token of the declaration
*/
struct Callable {
    params: Vec<String>,
    params_text: String,
    returns: Option<String>,
    body: Option<(usize, usize)>,
    end: usize,
}

/** The structural parser's state
 * Fields
    - path: &'a str - file
    - text: &'a str - content
    - tokens: &'a [Token] - tokens
    - partner: &'a [Option<usize>] - bracket partners
    - entities: Vec<Entity> - found so far
    - ordinals: BTreeMap<String, u32> - next overload ordinal per qualified name
    - routers: BTreeSet<String> - names bound to express() or Router()
    - pending_overloads: BTreeMap<String, Vec<String>> - bodiless overload signatures awaiting
      their implementation
*/
struct Parser<'a> {
    path: &'a str,
    text: &'a str,
    tokens: &'a [Token],
    partner: &'a [Option<usize>],
    entities: Vec<Entity>,
    ordinals: BTreeMap<String, u32>,
    routers: BTreeSet<String>,
    pending_overloads: BTreeMap<String, Vec<String>>,
}

/** Squeeze whitespace runs into single spaces
 * Input
    - text: &str - text
 * Output
    - String
*/
fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/** Digest tokens in a formatter-insensitive way: comments are already gone; semicolons, commas
 * before a closing bracket, and quote styles are ignored
 * Input
    - tokens: &[Token] - tokens of the entity
    - skip: Option<usize> - index (within tokens) of a token to leave out (the entity's name)
 * Output
    - String digest
*/
fn fingerprint(tokens: &[Token], skip: Option<usize>) -> String {
    let mut parts = Vec::with_capacity(tokens.len());
    for (index, token) in tokens.iter().enumerate() {
        if Some(index) == skip {
            parts.push("N:_".to_string());
            continue;
        }
        if token.is(";") {
            continue;
        }
        if token.is(",")
            && tokens
                .get(index + 1)
                .is_some_and(|next| next.is(")") || next.is("]") || next.is("}"))
        {
            continue;
        }
        parts.push(match token.kind {
            Kind::Str => format!("S:{}", token.literal().unwrap_or_default()),
            Kind::Template => format!("T:{}", token.literal().unwrap_or_default()),
            Kind::Ident => format!("I:{}", token.text),
            Kind::Number => format!("D:{}", token.text),
            Kind::Regex => format!("R:{}", token.text),
            Kind::Punct => format!("P:{}", token.text),
        });
    }
    digest("anchor/syntax/v1", &[parts.join("\u{1f}").as_bytes()])
}

impl<'a> Parser<'a> {
    /** The token at an index
     * Input
        - index: usize - index
     * Output
        - Option<&Token>
    */
    fn at(&self, index: usize) -> Option<&'a Token> {
        self.tokens.get(index)
    }

    /** Report whether the token at an index is a given text
     * Input
        - index: usize - index
        - text: &str - expected text
     * Output
        - bool
    */
    fn is(&self, index: usize, text: &str) -> bool {
        self.at(index).is_some_and(|token| token.is(text))
    }

    /** Report whether the token at an index is an identifier
     * Input
        - index: usize - index
     * Output
        - bool
    */
    fn ident(&self, index: usize) -> bool {
        self.at(index)
            .is_some_and(|token| token.kind == Kind::Ident)
    }

    /** Skip a balanced generic parameter list '<...>' starting at an index
     * Input
        - index: usize - index of a possible '<'
     * Output
        - usize index after it (unchanged when there is none)
    */
    fn skip_generics(&self, index: usize) -> usize {
        if !self.is(index, "<") {
            return index;
        }
        let mut depth = 0i32;
        let mut cursor = index;
        while let Some(token) = self.at(cursor) {
            match token.text.as_str() {
                "<" => depth += 1,
                ">" => depth -= 1,
                ">>" => depth -= 2,
                "{" | ";" => return index,
                _ => {}
            }
            cursor += 1;
            if depth <= 0 {
                return cursor;
            }
        }
        index
    }

    /** Find where an expression or member ends: at ';' or (optionally) ',' outside brackets, at
     * the limit, or at a line break where automatic semicolon insertion would end the statement
     * Input
        - start: usize - first token of the expression
        - limit: usize - exclusive limit
        - at_comma: bool - a ',' also ends it
     * Output
        - usize index of the first token after the expression
    */
    fn expression_end(&self, start: usize, limit: usize, at_comma: bool) -> usize {
        const CONTINUES_AFTER: &[&str] = &[
            "=",
            "=>",
            ",",
            ".",
            "?.",
            "(",
            "[",
            "{",
            "?",
            ":",
            "+",
            "-",
            "*",
            "/",
            "%",
            "&&",
            "||",
            "??",
            "|",
            "&",
            "<",
            ">",
            "<=",
            ">=",
            "==",
            "===",
            "!=",
            "!==",
            "!",
            "new",
            "return",
            "await",
            "typeof",
            "in",
            "of",
            "instanceof",
            "extends",
            "as",
        ];
        const CONTINUES_BEFORE: &[&str] = &[
            ".",
            "?.",
            "?",
            ":",
            "+",
            "-",
            "*",
            "/",
            "&&",
            "||",
            "??",
            "=>",
            ")",
            "]",
            "}",
            "|",
            "&",
            "=",
            "as",
            "instanceof",
            "in",
        ];
        let mut cursor = start;
        while cursor < limit {
            let token = &self.tokens[cursor];
            if token.is(";") || (at_comma && token.is(",")) {
                return cursor;
            }
            if token.is("}") || token.is(")") || token.is("]") {
                // A closing bracket without its opener here belongs to the container
                return cursor;
            }
            if cursor > start {
                let previous = &self.tokens[cursor - 1];
                if token.line > previous.line
                    && !CONTINUES_AFTER.contains(&previous.text.as_str())
                    && !CONTINUES_BEFORE.contains(&token.text.as_str())
                {
                    return cursor;
                }
            }
            match (token.kind, self.partner[cursor]) {
                (Kind::Punct, Some(close)) if close > cursor && close < limit => cursor = close + 1,
                _ => cursor += 1,
            }
        }
        limit
    }

    /** Read a parameter list '(...)': names (destructured names included) and the list as written
     * Input
        - open: usize - index of '('
     * Output
        - Option<(Vec<String>, String, usize)> names, text, and index of ')'
    */
    fn params(&self, open: usize) -> Option<(Vec<String>, String, usize)> {
        let close = self.partner[open]?;
        let mut names = Vec::new();
        let mut cursor = open + 1;
        // One parameter per top-level ',' segment: a name, or a destructuring pattern whose bound
        // names are the identifiers followed by ',', '}', ']' or '='
        while cursor < close {
            let mut first = cursor;
            while self.ident(first)
                && (MODIFIERS.contains(&self.tokens[first].text.as_str()))
                && !self.is(first + 1, ",")
                && !self.is(first + 1, ":")
            {
                first += 1;
            }
            if self.is(first, "...") {
                first += 1;
            }
            let end = self.expression_end(first, close, true);
            if self.ident(first) {
                names.push(self.tokens[first].text.clone());
            } else if let Some(pattern_end) = self.partner.get(first).copied().flatten() {
                for index in first + 1..pattern_end {
                    if self.ident(index)
                        && self.at(index + 1).is_some_and(|next| {
                            next.is(",") || next.is("}") || next.is("]") || next.is("=")
                        })
                    {
                        names.push(self.tokens[index].text.clone());
                    }
                }
            }
            cursor = end.max(first + 1) + 1;
        }
        let text = squeeze(&self.text[self.tokens[open].start..self.tokens[close].end]);
        Some((names, text, close))
    }

    /** Read a function's header from its parameter list: optional return type, then a braced body
     * or (for an arrow) an expression body; a header ending in ';' is a bodiless overload
     * Input
        - open: usize - index of '('
        - arrow: bool - an arrow function (expects '=>')
        - limit: usize - exclusive limit
     * Output
        - Option<Callable>
    */
    fn callable(&self, open: usize, arrow: bool, limit: usize) -> Option<Callable> {
        let (params, params_text, close) = self.params(open)?;
        let mut cursor = close + 1;
        let mut returns = None;
        if self.is(cursor, ":") {
            let start = cursor + 1;
            let mut depth = 0i32;
            while cursor < limit {
                let token = &self.tokens[cursor];
                match token.text.as_str() {
                    "<" | "(" | "[" => depth += 1,
                    ">" | ")" | "]" => depth -= 1,
                    ">>" => depth -= 2,
                    "{" if depth == 0 && !self.is(cursor - 1, ":") && !self.is(cursor - 1, "|") => {
                        break
                    }
                    "{" => {
                        if let Some(end) = self.partner[cursor] {
                            cursor = end;
                        }
                    }
                    "=>" | ";" if depth <= 0 => break,
                    _ => {}
                }
                cursor += 1;
            }
            if cursor > start {
                returns = Some(squeeze(
                    &self.text[self.tokens[start].start..self.tokens[cursor - 1].end],
                ));
            }
        }
        if arrow {
            if !self.is(cursor, "=>") {
                return None;
            }
            cursor += 1;
        }
        if self.is(cursor, "{") {
            let end = self.partner[cursor]?;
            return Some(Callable {
                params,
                params_text,
                returns,
                body: Some((cursor, end)),
                end,
            });
        }
        if arrow {
            let end = self.expression_end(cursor, limit, true).max(cursor + 1) - 1;
            return Some(Callable {
                params,
                params_text,
                returns,
                body: Some((cursor, end)),
                end,
            });
        }
        // A bodiless declaration (TypeScript overload or abstract/interface member)
        let end = if self.is(cursor, ";") {
            cursor
        } else {
            cursor.saturating_sub(1)
        };
        Some(Callable {
            params,
            params_text,
            returns,
            body: None,
            end,
        })
    }

    /** Find an arrow function or function expression starting at an index
     * Input
        - start: usize - first token of the value
        - limit: usize - exclusive limit
     * Output
        - Option<Callable>
    */
    fn function_value(&self, start: usize, limit: usize) -> Option<Callable> {
        let mut cursor = start;
        if self.is(cursor, "async") {
            cursor += 1;
        }
        if self.is(cursor, "function") {
            cursor += 1;
            if self.is(cursor, "*") {
                cursor += 1;
            }
            if self.ident(cursor) && !self.is(cursor, "(") {
                cursor += 1;
            }
            cursor = self.skip_generics(cursor);
            return self
                .is(cursor, "(")
                .then(|| self.callable(cursor, false, limit))
                .flatten();
        }
        cursor = self.skip_generics(cursor);
        if self.is(cursor, "(") {
            return self.callable(cursor, true, limit);
        }
        // A single parameter without parentheses: x => ...
        if self.ident(cursor) && self.is(cursor + 1, "=>") {
            let name = self.tokens[cursor].text.clone();
            let body_start = cursor + 2;
            let (body, end) = if self.is(body_start, "{") {
                let end = self.partner[body_start]?;
                (Some((body_start, end)), end)
            } else {
                let end = self
                    .expression_end(body_start, limit, true)
                    .max(body_start + 1)
                    - 1;
                (Some((body_start, end)), end)
            };
            return Some(Callable {
                params: vec![name.clone()],
                params_text: name,
                returns: None,
                body,
                end,
            });
        }
        None
    }

    /** Record an entity spanning tokens, with its fingerprints and source digest
     * Input
        - kind: EntityKind - kind
        - name: &str - own name
        - container: Option<&str> - qualified name of the enclosing entity
        - first: usize - first token
        - last: usize - last token
        - name_index: Option<usize> - token of the name (left out of the shape fingerprint)
        - signature: String - declared shape
        - params: Vec<String> - parameter names
        - facts: Vec<Fact> - facts
     * Output
        - usize index of the new entity
    */
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        kind: EntityKind,
        name: &str,
        container: Option<&str>,
        first: usize,
        last: usize,
        name_index: Option<usize>,
        signature: String,
        params: Vec<String>,
        facts: Vec<Fact>,
    ) -> usize {
        let qualified =
            container.map_or_else(|| name.to_string(), |owner| format!("{owner}.{name}"));
        let ordinal = self
            .ordinals
            .entry(format!("{}#{qualified}", kind.name()))
            .or_insert(0);
        let overload = *ordinal;
        *ordinal += 1;
        let span = &self.tokens[first..=last.min(self.tokens.len() - 1)];
        let start_byte = span.first().map_or(0, |token| token.start);
        let end_byte = span.last().map_or(0, |token| token.end);
        let overloads = self
            .pending_overloads
            .remove(&qualified)
            .unwrap_or_default();
        self.entities.push(Entity {
            language: language_of(self.path),
            kind,
            path: self.path.into(),
            module: module_of(self.path),
            name: name.into(),
            qualified,
            enclosing: container.map(str::to_string),
            overload,
            signature,
            overloads,
            start_line: span.first().map_or(1, |token| token.line),
            end_line: span.last().map_or(1, |token| {
                token.line + self.text[token.start..token.end].matches('\n').count()
            }),
            start_byte,
            end_byte,
            syntax_fingerprint: fingerprint(span, None),
            shape_fingerprint: fingerprint(span, name_index.map(|index| index - first)),
            source_digest: source_digest(&self.text[start_byte..end_byte]),
            params,
            facts,
            route: None,
            sql: None,
            analyzer: format!("typescript/{ANALYZER_VERSION}"),
        });
        self.entities.len() - 1
    }

    /** Record a function or method from its header and callable, analyzing its body and looking
     * for nested declarations in it
     * Input
        - kind: EntityKind - Function or Method
        - name_index: usize - token of the name
        - first: usize - first token of the declaration (modifiers included)
        - container: &Container - where it is declared
        - callable: Callable - its parameters and body
        - prefix: &str - text before the name in the signature ("get ", "static ")
     * Output
        - None
    */
    fn function(
        &mut self,
        kind: EntityKind,
        name_index: usize,
        first: usize,
        container: &Container,
        callable: Callable,
        prefix: &str,
    ) {
        let name = self.tokens[name_index].text.clone();
        let name = name.trim_matches(['"', '\'']).to_string();
        let qualified = container
            .prefix()
            .map_or_else(|| name.clone(), |owner| format!("{owner}.{name}"));
        let signature = format!(
            "{prefix}{name}{}{}",
            callable.params_text,
            callable
                .returns
                .as_deref()
                .map(|returns| format!(": {returns}"))
                .unwrap_or_default()
        );
        let Some((body_start, body_end)) = callable.body else {
            self.pending_overloads
                .entry(qualified)
                .or_default()
                .push(signature);
            return;
        };
        let mut facts = Vec::new();
        for param in callable.params.iter() {
            facts.push(Fact {
                kind: "param".into(),
                value: param.clone(),
                span: self.span(name_index, name_index),
                resolution: Resolution::Resolved,
                note: None,
            });
        }
        if let Some(returns) = &callable.returns {
            facts.push(Fact {
                kind: "returns".into(),
                value: returns.clone(),
                span: self.span(name_index, name_index),
                resolution: Resolution::Resolved,
                note: None,
            });
        }
        facts.extend(self.body_facts(&callable.params, body_start, body_end));
        self.push(
            kind,
            &name,
            container.prefix(),
            first,
            callable.end,
            Some(name_index),
            signature,
            callable.params.clone(),
            facts,
        );
        if self.is(body_start, "{") {
            self.statements(body_start + 1, body_end, &Container::Function(qualified));
        }
    }

    /** The span of tokens as lines
     * Input
        - first: usize - first token
        - last: usize - last token
     * Output
        - Span
    */
    fn span(&self, first: usize, last: usize) -> Span {
        Span {
            path: self.path.into(),
            start_line: self.tokens.get(first).map_or(1, |token| token.line),
            end_line: self.tokens.get(last).map_or(1, |token| token.line),
        }
    }

    /** Walk statements between two tokens, recording declarations
     * Input
        - start: usize - first token
        - limit: usize - exclusive limit
        - container: &Container - where they are declared
     * Output
        - None
    */
    fn statements(&mut self, start: usize, limit: usize, container: &Container) {
        let mut cursor = start;
        while cursor < limit {
            let first = cursor;
            // Decorators and modifiers before a declaration
            while self.is(cursor, "@") {
                cursor += 1;
                while self.ident(cursor) || self.is(cursor, ".") {
                    cursor += 1;
                }
                if self.is(cursor, "(") {
                    cursor = self.partner[cursor].map_or(cursor + 1, |close| close + 1);
                }
            }
            while ["export", "default", "declare", "abstract"]
                .iter()
                .any(|word| self.is(cursor, word))
                || (self.is(cursor, "async") && self.is(cursor + 1, "function"))
            {
                cursor += 1;
            }
            let Some(token) = self.at(cursor) else { break };
            if cursor >= limit {
                break;
            }
            let next = match token.text.as_str() {
                "function" if token.kind == Kind::Ident => {
                    self.function_declaration(first, cursor, limit, container)
                }
                "class" if token.kind == Kind::Ident => self.class(first, cursor, None, container),
                "interface" if token.kind == Kind::Ident && self.ident(cursor + 1) => {
                    self.interface(first, cursor, container)
                }
                "type"
                    if token.kind == Kind::Ident
                        && self.ident(cursor + 1)
                        && self.is(self.skip_generics(cursor + 2), "=") =>
                {
                    self.type_alias(first, cursor, limit, container)
                }
                "const" | "let" | "var" if token.kind == Kind::Ident => {
                    self.variable(first, cursor, limit, container)
                }
                "{" | "(" | "[" => self.partner[cursor].map_or(cursor + 1, |close| {
                    if token.text == "{" && close < limit {
                        self.statements(cursor + 1, close, container);
                    }
                    close + 1
                }),
                _ => cursor + 1,
            };
            cursor = next.max(first + 1);
        }
    }

    /** Read 'function NAME(...) ...'
     * Input
        - first: usize - first token (modifiers included)
        - keyword: usize - index of 'function'
        - limit: usize - exclusive limit
        - container: &Container - where it is declared
     * Output
        - usize index after the declaration
    */
    fn function_declaration(
        &mut self,
        first: usize,
        keyword: usize,
        limit: usize,
        container: &Container,
    ) -> usize {
        let mut cursor = keyword + 1;
        if self.is(cursor, "*") {
            cursor += 1;
        }
        if !self.ident(cursor) {
            return keyword + 1;
        }
        let name_index = cursor;
        cursor = self.skip_generics(cursor + 1);
        if !self.is(cursor, "(") {
            return keyword + 1;
        }
        match self.callable(cursor, false, limit) {
            Some(callable) => {
                let end = callable.end;
                self.function(
                    EntityKind::Function,
                    name_index,
                    first,
                    container,
                    callable,
                    "",
                );
                end + 1
            }
            None => keyword + 1,
        }
    }

    /** Read 'class [NAME] [extends X] [implements Y] { ... }'
     * Input
        - first: usize - first token (modifiers included)
        - keyword: usize - index of 'class'
        - given: Option<(String, usize)> - the name from 'const NAME = class', and its token
        - container: &Container - where it is declared
     * Output
        - usize index after the class
    */
    fn class(
        &mut self,
        first: usize,
        keyword: usize,
        given: Option<(String, usize)>,
        container: &Container,
    ) -> usize {
        let mut cursor = keyword + 1;
        let (name, name_index) = match given {
            Some(given) => given,
            None if self.ident(cursor) && !self.is(cursor, "extends") => {
                cursor += 1;
                (self.tokens[cursor - 1].text.clone(), cursor - 1)
            }
            None => return keyword + 1,
        };
        while cursor < self.tokens.len() && !self.is(cursor, "{") {
            cursor += 1;
        }
        let Some(close) = self.partner.get(cursor).copied().flatten() else {
            return keyword + 1;
        };
        let qualified = container
            .prefix()
            .map_or_else(|| name.clone(), |owner| format!("{owner}.{name}"));
        let header = squeeze(&self.text[self.tokens[keyword].start..self.tokens[cursor].start]);
        let index = self.push(
            EntityKind::Class,
            &name,
            container.prefix(),
            first,
            close,
            Some(name_index),
            header,
            Vec::new(),
            Vec::new(),
        );
        let before = self.entities.len();
        self.class_members(cursor + 1, close, &qualified);
        let members = self.entities[before..]
            .iter()
            .filter(|entity| entity.enclosing.as_deref() == Some(qualified.as_str()))
            .map(|entity| Fact {
                kind: "member".into(),
                value: format!("{} {}", entity.kind.name(), entity.name),
                span: Span {
                    path: self.path.into(),
                    start_line: entity.start_line,
                    end_line: entity.start_line,
                },
                resolution: Resolution::Resolved,
                note: None,
            })
            .collect::<Vec<_>>();
        self.entities[index].facts = members;
        close + 1
    }

    /** Read the members of a class body
     * Input
        - start: usize - first token after '{'
        - limit: usize - index of '}'
        - class: &str - qualified class name
     * Output
        - None
    */
    fn class_members(&mut self, start: usize, limit: usize, class: &str) {
        let container = Container::Class(class.to_string());
        let mut cursor = start;
        while cursor < limit {
            if self.is(cursor, ";") || self.is(cursor, ",") {
                cursor += 1;
                continue;
            }
            let first = cursor;
            while self.is(cursor, "@") {
                cursor += 1;
                while self.ident(cursor) || self.is(cursor, ".") {
                    cursor += 1;
                }
                if self.is(cursor, "(") {
                    cursor = self.partner[cursor].map_or(cursor + 1, |close| close + 1);
                }
            }
            let mut prefix = String::new();
            while self.ident(cursor)
                && MODIFIERS.contains(&self.tokens[cursor].text.as_str())
                && !self.is(cursor + 1, "(")
                && !self.is(cursor + 1, ":")
                && !self.is(cursor + 1, "=")
            {
                if self.tokens[cursor].text == "static" {
                    prefix.push_str("static ");
                }
                cursor += 1;
            }
            if (self.is(cursor, "get") || self.is(cursor, "set")) && self.ident(cursor + 1) {
                prefix.push_str(&self.tokens[cursor].text);
                prefix.push(' ');
                cursor += 1;
            }
            if self.is(cursor, "*") {
                cursor += 1;
            }
            if self.is(cursor, "#") {
                cursor += 1;
            }
            let name_index = cursor;
            let Some(token) = self.at(cursor) else { break };
            if self.is(cursor, "[") {
                cursor = self.expression_end(cursor, limit, false) + 1;
                continue;
            }
            if !matches!(token.kind, Kind::Ident | Kind::Str | Kind::Number) {
                cursor += 1;
                continue;
            }
            cursor += 1;
            if self.is(cursor, "?") || self.is(cursor, "!") {
                cursor += 1;
            }
            cursor = self.skip_generics(cursor);
            if self.is(cursor, "(") {
                match self.callable(cursor, false, limit) {
                    Some(callable) => {
                        let end = callable.end;
                        self.function(
                            EntityKind::Method,
                            name_index,
                            first,
                            &container,
                            callable,
                            &prefix,
                        );
                        cursor = end + 1;
                    }
                    None => cursor += 1,
                }
                continue;
            }
            // A field: name [: Type] [= value]
            let end = self.expression_end(cursor, limit, false);
            let mut value_start = None;
            let mut scan = cursor;
            while scan < end {
                if self.is(scan, "=") {
                    value_start = Some(scan + 1);
                    break;
                }
                scan = self.partner[scan]
                    .filter(|close| *close > scan && *close < end)
                    .map_or(scan + 1, |close| close + 1);
            }
            if let Some(callable) = value_start.and_then(|value| self.function_value(value, limit))
            {
                let last = callable.end;
                self.function(
                    EntityKind::Method,
                    name_index,
                    first,
                    &container,
                    callable,
                    &prefix,
                );
                cursor = last + 1;
                continue;
            }
            let last = end.saturating_sub(1).max(name_index);
            let name = token.text.trim_matches(['"', '\'']).to_string();
            let signature =
                squeeze(&self.text[self.tokens[name_index].start..self.tokens[last].end]);
            let signature = signature
                .split(" = ")
                .next()
                .unwrap_or(&signature)
                .to_string();
            self.push(
                EntityKind::Property,
                &name,
                Some(class),
                first,
                last,
                Some(name_index),
                signature,
                Vec::new(),
                Vec::new(),
            );
            cursor = end + 1;
        }
    }

    /** Read 'interface NAME { ... }'
     * Input
        - first: usize - first token (modifiers included)
        - keyword: usize - index of 'interface'
        - container: &Container - where it is declared
     * Output
        - usize index after it
    */
    fn interface(&mut self, first: usize, keyword: usize, container: &Container) -> usize {
        let name_index = keyword + 1;
        let mut cursor = name_index + 1;
        while cursor < self.tokens.len() && !self.is(cursor, "{") {
            cursor += 1;
        }
        let Some(close) = self.partner.get(cursor).copied().flatten() else {
            return keyword + 1;
        };
        let name = self.tokens[name_index].text.clone();
        let header = squeeze(&self.text[self.tokens[keyword].start..self.tokens[cursor].start]);
        self.push(
            EntityKind::Object,
            &name,
            container.prefix(),
            first,
            close,
            Some(name_index),
            header,
            Vec::new(),
            Vec::new(),
        );
        let qualified = container
            .prefix()
            .map_or_else(|| name.clone(), |owner| format!("{owner}.{name}"));
        self.type_members(cursor + 1, close, &qualified);
        close + 1
    }

    /** Read 'type NAME = { ... }' (other type aliases are skipped)
     * Input
        - first: usize - first token
        - keyword: usize - index of 'type'
        - limit: usize - exclusive limit
        - container: &Container - where it is declared
     * Output
        - usize index after it
    */
    fn type_alias(
        &mut self,
        first: usize,
        keyword: usize,
        limit: usize,
        container: &Container,
    ) -> usize {
        let name_index = keyword + 1;
        let equals = self.skip_generics(keyword + 2);
        if !self.is(equals + 1, "{") {
            return self.expression_end(equals + 1, limit, false) + 1;
        }
        let Some(close) = self.partner[equals + 1] else {
            return keyword + 1;
        };
        let name = self.tokens[name_index].text.clone();
        let header = squeeze(&self.text[self.tokens[keyword].start..self.tokens[equals].end]);
        self.push(
            EntityKind::Object,
            &name,
            container.prefix(),
            first,
            close,
            Some(name_index),
            header,
            Vec::new(),
            Vec::new(),
        );
        let qualified = container
            .prefix()
            .map_or_else(|| name.clone(), |owner| format!("{owner}.{name}"));
        self.type_members(equals + 2, close, &qualified);
        close + 1
    }

    /** Read the members of an interface or object type: fields (nested type literals qualified
     * further) and method signatures
     * Input
        - start: usize - first token after '{'
        - limit: usize - index of '}'
        - owner: &str - qualified owner name
     * Output
        - None
    */
    fn type_members(&mut self, start: usize, limit: usize, owner: &str) {
        let mut cursor = start;
        while cursor < limit {
            if self.is(cursor, ";") || self.is(cursor, ",") || self.is(cursor, "readonly") {
                cursor += 1;
                continue;
            }
            let name_index = cursor;
            let Some(token) = self.at(cursor) else { break };
            if !matches!(token.kind, Kind::Ident | Kind::Str) || self.is(cursor, "[") {
                cursor = self.expression_end(cursor, limit, true) + 1;
                continue;
            }
            let name = token.text.trim_matches(['"', '\'']).to_string();
            cursor += 1;
            if self.is(cursor, "?") {
                cursor += 1;
            }
            let end = self.expression_end(cursor, limit, true);
            let last = end.saturating_sub(1).max(name_index);
            let signature =
                squeeze(&self.text[self.tokens[name_index].start..self.tokens[last].end]);
            let kind = if self.is(cursor, "(") {
                EntityKind::Method
            } else {
                EntityKind::Property
            };
            self.push(
                kind,
                &name,
                Some(owner),
                name_index,
                last,
                Some(name_index),
                signature,
                Vec::new(),
                Vec::new(),
            );
            if self.is(cursor, ":") && self.is(cursor + 1, "{") {
                if let Some(close) = self.partner[cursor + 1] {
                    self.type_members(cursor + 2, close, &format!("{owner}.{name}"));
                }
            }
            cursor = end + 1;
        }
    }

    /** Read 'const|let|var NAME [: T] = VALUE': an object literal, a function value, a class
     * expression, or a router made by express() or Router()
     * Input
        - first: usize - first token (modifiers included)
        - keyword: usize - index of the keyword
        - limit: usize - exclusive limit
        - container: &Container - where it is declared
     * Output
        - usize index after the statement
    */
    fn variable(
        &mut self,
        first: usize,
        keyword: usize,
        limit: usize,
        container: &Container,
    ) -> usize {
        let name_index = keyword + 1;
        let end = self.expression_end(name_index, limit, false);
        if !self.ident(name_index) {
            return end + 1;
        }
        let name = self.tokens[name_index].text.clone();
        let mut equals = name_index + 1;
        while equals < end && !self.is(equals, "=") {
            equals = self.partner[equals]
                .filter(|close| *close > equals && *close < end)
                .map_or(equals + 1, |close| close + 1);
        }
        if equals >= end {
            return end + 1;
        }
        let value = equals + 1;
        if let Some(callable) = self.function_value(value, limit) {
            let last = callable.end;
            self.function(
                EntityKind::Function,
                name_index,
                first,
                container,
                callable,
                "",
            );
            return self.expression_end(last + 1, limit, false).max(last + 1) + 1;
        }
        if self.is(value, "class") {
            return self.class(first, value, Some((name.clone(), name_index)), container);
        }
        // express(), Router(), express.Router()
        let call = (value..end)
            .map(|index| self.tokens[index].text.as_str())
            .collect::<Vec<_>>();
        if matches!(
            call.as_slice(),
            ["express", "(", ")"] | ["Router", "(", ")"] | ["express", ".", "Router", "(", ")"]
        ) {
            self.routers.insert(name);
            return end + 1;
        }
        if self.is(value, "{") && *container == Container::Module {
            if let Some(close) = self.partner[value] {
                self.push(
                    EntityKind::Object,
                    &name,
                    None,
                    first,
                    close,
                    Some(name_index),
                    format!("const {name}"),
                    Vec::new(),
                    Vec::new(),
                );
                self.object_members(value + 1, close, &name);
            }
        }
        end + 1
    }

    /** Read the members of an object literal: properties (nested object literals qualified
     * further), methods, and function-valued properties
     * Input
        - start: usize - first token after '{'
        - limit: usize - index of '}'
        - owner: &str - qualified owner name
     * Output
        - None
    */
    fn object_members(&mut self, start: usize, limit: usize, owner: &str) {
        let container = Container::Class(owner.to_string());
        let mut cursor = start;
        while cursor < limit {
            if self.is(cursor, ",") {
                cursor += 1;
                continue;
            }
            if self.is(cursor, "...") || self.is(cursor, "[") {
                cursor = self.expression_end(cursor, limit, true) + 1;
                continue;
            }
            let first = cursor;
            let mut prefix = String::new();
            if (self.is(cursor, "async") || self.is(cursor, "get") || self.is(cursor, "set"))
                && matches!(
                    self.at(cursor + 1).map(|token| token.kind),
                    Some(Kind::Ident | Kind::Str)
                )
            {
                prefix = format!("{} ", self.tokens[cursor].text);
                cursor += 1;
            }
            if self.is(cursor, "*") {
                cursor += 1;
            }
            let name_index = cursor;
            let Some(token) = self.at(cursor) else { break };
            if !matches!(token.kind, Kind::Ident | Kind::Str | Kind::Number) {
                cursor += 1;
                continue;
            }
            let name = token.text.trim_matches(['"', '\'']).to_string();
            cursor += 1;
            if self.is(cursor, "(") {
                match self.callable(cursor, false, limit) {
                    Some(callable) => {
                        let end = callable.end;
                        self.function(
                            EntityKind::Method,
                            name_index,
                            first,
                            &container,
                            callable,
                            &prefix,
                        );
                        cursor = end + 1;
                    }
                    None => cursor += 1,
                }
                continue;
            }
            if !self.is(cursor, ":") {
                // Shorthand property
                self.push(
                    EntityKind::Property,
                    &name,
                    Some(owner),
                    name_index,
                    name_index,
                    Some(name_index),
                    name.clone(),
                    Vec::new(),
                    Vec::new(),
                );
                cursor += 1;
                continue;
            }
            let value = cursor + 1;
            if let Some(callable) = self.function_value(value, limit) {
                let end = callable.end;
                self.function(
                    EntityKind::Method,
                    name_index,
                    first,
                    &container,
                    callable,
                    &prefix,
                );
                cursor = self.expression_end(end + 1, limit, true).max(end + 1) + 1;
                continue;
            }
            let end = self.expression_end(value, limit, true);
            let last = end.saturating_sub(1).max(name_index);
            let nested = self.is(value, "{").then(|| self.partner[value]).flatten();
            let signature = if nested.is_some() {
                format!("{name}: {{...}}")
            } else {
                name.clone()
            };
            let mut facts = Vec::new();
            if nested.is_none() && value < end {
                // Literal values are never kept: only what kind of value it is, or the names it
                // refers to
                facts.push(Fact {
                    kind: "value".into(),
                    value: self.value_shape(value, end),
                    span: self.span(value, last),
                    resolution: Resolution::Resolved,
                    note: None,
                });
            }
            self.push(
                EntityKind::Property,
                &name,
                Some(owner),
                name_index,
                last,
                Some(name_index),
                signature,
                Vec::new(),
                facts,
            );
            if let Some(close) = nested {
                self.object_members(value + 1, close, &format!("{owner}.{name}"));
            }
            cursor = end + 1;
        }
    }

    /** Describe a value without its literals: "number literal", "string literal", or the
     * expression with every literal replaced by '?'
     * Input
        - start: usize - first token
        - end: usize - exclusive end
     * Output
        - String
    */
    fn value_shape(&self, start: usize, end: usize) -> String {
        if end == start + 1 {
            match self.tokens[start].kind {
                Kind::Number => return "number literal (value withheld)".into(),
                Kind::Str | Kind::Template => return "string literal (value withheld)".into(),
                Kind::Regex => return "regular expression (value withheld)".into(),
                _ => {}
            }
        }
        self.tokens[start..end]
            .iter()
            .map(|token| match token.kind {
                Kind::Number | Kind::Str | Kind::Template | Kind::Regex => "?".to_string(),
                _ => token.text.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /** Read a function body's facts: reads and writes of its parameters and of 'this' (a
     * parameter shadowed by a local declaration is not the parameter), calls, and side effects
     * inferred from writes and effectful callee names
     * Input
        - params: &[String] - parameter names
        - start: usize - first body token
        - end: usize - last body token
     * Output
        - Vec<Fact> deduplicated by kind and value, first occurrence kept
    */
    fn body_facts(&self, params: &[String], start: usize, end: usize) -> Vec<Fact> {
        let mut facts: Vec<Fact> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut add = |facts: &mut Vec<Fact>,
                       kind: &str,
                       value: String,
                       line: usize,
                       resolution: Resolution,
                       note: Option<&str>| {
            if seen.insert((kind.to_string(), value.clone())) {
                facts.push(Fact {
                    kind: kind.into(),
                    value,
                    span: Span {
                        path: self.path.into(),
                        start_line: line,
                        end_line: line,
                    },
                    resolution,
                    note: note.map(str::to_string),
                });
            }
        };
        // Scopes: (index of the closing token, names declared in it)
        let mut scopes: Vec<(usize, BTreeSet<String>)> = vec![(end, BTreeSet::new())];
        let mut cursor = start;
        while cursor <= end && cursor < self.tokens.len() {
            scopes.retain(|(close, _)| *close >= cursor);
            let token = &self.tokens[cursor];
            let shadowed = |scopes: &Vec<(usize, BTreeSet<String>)>, name: &str| {
                scopes.iter().any(|(_, names)| names.contains(name))
            };
            if token.is("{") {
                if let Some(close) = self.partner[cursor] {
                    scopes.push((close, BTreeSet::new()));
                }
            }
            // Declarations shadow parameters for the rest of their block
            if matches!(token.text.as_str(), "const" | "let" | "var") && token.kind == Kind::Ident {
                let pattern_end = self.expression_end(cursor + 1, end + 1, false);
                let mut names = BTreeSet::new();
                if self.ident(cursor + 1) {
                    names.insert(self.tokens[cursor + 1].text.clone());
                } else if let Some(close) = self.partner.get(cursor + 1).copied().flatten() {
                    for index in cursor + 2..close.min(pattern_end) {
                        if self.ident(index) && !self.is(index + 1, ":") {
                            names.insert(self.tokens[index].text.clone());
                        }
                    }
                }
                if let Some((_, top)) = scopes.last_mut() {
                    top.extend(names);
                }
            }
            if token.is("function") && self.ident(cursor + 1) {
                if let Some((_, top)) = scopes.last_mut() {
                    top.insert(self.tokens[cursor + 1].text.clone());
                }
            }
            // Nested function parameters shadow for the nested function's extent
            if token.is("(") {
                if let Some(close) = self.partner[cursor] {
                    let arrow = self.is(close + 1, "=>");
                    let function = cursor > 0
                        && (self.is(cursor - 1, "function")
                            || (self.ident(cursor - 1)
                                && cursor > 1
                                && self.is(cursor - 2, "function")));
                    let catch = cursor > 0 && self.is(cursor - 1, "catch");
                    if arrow || function || catch {
                        let body_end = if arrow {
                            if self.is(close + 2, "{") {
                                self.partner[close + 2].unwrap_or(end)
                            } else {
                                self.expression_end(close + 2, end + 1, true)
                            }
                        } else {
                            let open = close + 1;
                            if self.is(open, "{") {
                                self.partner[open].unwrap_or(end)
                            } else {
                                end
                            }
                        };
                        if let Some((names, _, _)) = self.params(cursor) {
                            scopes.push((body_end, names.into_iter().collect()));
                        }
                    }
                }
            }
            if self.ident(cursor)
                && self.is(cursor + 1, "=>")
                && !(cursor > 0 && self.is(cursor - 1, "."))
            {
                let body_end = if self.is(cursor + 2, "{") {
                    self.partner[cursor + 2].unwrap_or(end)
                } else {
                    self.expression_end(cursor + 2, end + 1, true)
                };
                scopes.push((body_end, BTreeSet::from([token.text.clone()])));
            }
            let after_dot = cursor > 0 && (self.is(cursor - 1, ".") || self.is(cursor - 1, "?."));
            if token.kind == Kind::Ident
                && !after_dot
                && (self.is(cursor + 1, ".") || self.is(cursor + 1, "?."))
            {
                // A member chain: base.a.b
                let mut chain = vec![token.text.clone()];
                let mut last = cursor;
                while (self.is(last + 1, ".") || self.is(last + 1, "?.")) && self.ident(last + 2) {
                    chain.push(self.tokens[last + 2].text.clone());
                    last += 2;
                }
                let base = token.text.as_str();
                let is_param = params.iter().any(|param| param == base) && !shadowed(&scopes, base);
                let is_this = base == "this";
                let display = if is_this {
                    chain[1..].join(".")
                } else {
                    chain.join(".")
                };
                let line = token.line;
                if chain.len() > 1 {
                    if self.is(last + 1, "(") {
                        add(
                            &mut facts,
                            "calls",
                            display.clone(),
                            line,
                            Resolution::Resolved,
                            None,
                        );
                        let method = chain.last().map(String::as_str).unwrap_or_default();
                        if EFFECTFUL.contains(&method) {
                            add(
                                &mut facts,
                                "side_effect",
                                format!("calls {display}"),
                                line,
                                Resolution::Partial,
                                Some("inferred from the callee's name, not proven"),
                            );
                        }
                    } else if is_param || is_this {
                        let assigned = self.at(last + 1).is_some_and(|next| {
                            matches!(
                                next.text.as_str(),
                                "=" | "+="
                                    | "-="
                                    | "*="
                                    | "/="
                                    | "%="
                                    | "||="
                                    | "&&="
                                    | "??="
                                    | "++"
                                    | "--"
                            )
                        }) || (cursor > 0
                            && (self.is(cursor - 1, "++") || self.is(cursor - 1, "--")));
                        if assigned {
                            add(
                                &mut facts,
                                "writes",
                                display.clone(),
                                line,
                                Resolution::Resolved,
                                None,
                            );
                            add(
                                &mut facts,
                                "side_effect",
                                format!("writes {display}"),
                                line,
                                Resolution::Resolved,
                                None,
                            );
                        } else {
                            add(
                                &mut facts,
                                "reads",
                                display,
                                line,
                                Resolution::Resolved,
                                None,
                            );
                        }
                    }
                }
                cursor = last + 1;
                continue;
            }
            if token.kind == Kind::Ident
                && !after_dot
                && self.is(cursor + 1, "(")
                && !KEYWORDS.contains(&token.text.as_str())
                && !(cursor > 0 && self.is(cursor - 1, "function"))
            {
                add(
                    &mut facts,
                    "calls",
                    token.text.clone(),
                    token.line,
                    Resolution::Resolved,
                    None,
                );
            }
            cursor += 1;
        }
        facts
    }

    /** The innermost function or method entity whose byte span holds an offset
     * Input
        - offset: usize - byte offset
     * Output
        - Option<&Entity>
    */
    fn enclosing_function(&self, offset: usize) -> Option<&Entity> {
        self.entities
            .iter()
            .filter(|entity| matches!(entity.kind, EntityKind::Function | EntityKind::Method))
            .filter(|entity| entity.start_byte <= offset && offset < entity.end_byte)
            .min_by_key(|entity| entity.end_byte - entity.start_byte)
    }

    /** Find Express-style route registrations: ROUTER.VERB('/path', ...middleware, handler) where
     * ROUTER was made by express() or Router(), or is named app or *router
     * Input
        - None (uses self)
     * Output
        - None (adds endpoint entities)
    */
    fn routes(&mut self) {
        let mut found = Vec::new();
        for index in 0..self.tokens.len() {
            let Some(receiver) = self.at(index).filter(|token| token.kind == Kind::Ident) else {
                continue;
            };
            let lower = receiver.text.to_ascii_lowercase();
            let router = self.routers.contains(&receiver.text)
                || lower == "app"
                || lower.ends_with("router");
            if !router || !self.is(index + 1, ".") || !self.is(index + 3, "(") {
                continue;
            }
            let verb = self
                .tokens
                .get(index + 2)
                .map(|token| token.text.to_ascii_lowercase())
                .unwrap_or_default();
            if !VERBS.contains(&verb.as_str()) {
                continue;
            }
            let Some(path_token) = self
                .at(index + 4)
                .filter(|token| matches!(token.kind, Kind::Str | Kind::Template) && !token.dynamic)
            else {
                continue;
            };
            let Some(close) = self.partner[index + 3] else {
                continue;
            };
            found.push((
                index,
                verb,
                normalize_route(path_token.literal().unwrap_or_default()),
                close,
            ));
        }
        for (index, verb, route, close) in found {
            // Arguments at depth 0 after the path
            let mut arguments = Vec::new();
            let mut cursor = index + 5;
            while cursor < close {
                if self.is(cursor, ",") {
                    cursor += 1;
                    continue;
                }
                let end = self.expression_end(cursor, close, true);
                arguments.push((cursor, end));
                cursor = end.max(cursor + 1);
            }
            let verb_upper = verb.to_ascii_uppercase();
            let name = format!("{verb_upper} {route}");
            let mut facts = vec![Fact {
                kind: "route".into(),
                value: name.clone(),
                span: self.span(index, close),
                resolution: Resolution::Resolved,
                note: None,
            }];
            let handler = arguments.last().and_then(|(first, end)| {
                let words = (*first..*end)
                    .map(|at| self.tokens[at].text.as_str())
                    .collect::<Vec<_>>();
                let simple = words.iter().enumerate().all(|(position, word)| {
                    if position % 2 == 0 {
                        self.ident(first + position)
                    } else {
                        *word == "."
                    }
                });
                simple.then(|| words.concat())
            });
            for (first, end) in arguments.iter().take(arguments.len().saturating_sub(1)) {
                facts.push(Fact {
                    kind: "middleware".into(),
                    value: squeeze(
                        &self.text[self.tokens[*first].start
                            ..self.tokens[end.saturating_sub(1).max(*first)].end],
                    ),
                    span: self.span(*first, *first),
                    resolution: Resolution::Resolved,
                    note: None,
                });
            }
            match &handler {
                Some(symbol) => facts.push(Fact {
                    kind: "handler".into(),
                    value: symbol.clone(),
                    span: self.span(index, close),
                    resolution: Resolution::Resolved,
                    note: None,
                }),
                None => {
                    if let Some((first, end)) = arguments.last() {
                        if let Some(callable) = self.function_value(*first, *end) {
                            if let Some((body_start, body_end)) = callable.body {
                                facts.extend(self.body_facts(
                                    &callable.params,
                                    body_start,
                                    body_end,
                                ));
                            }
                        }
                    }
                    facts.push(Fact {
                        kind: "handler".into(),
                        value: "(inline)".into(),
                        span: self.span(index, close),
                        resolution: Resolution::Resolved,
                        note: None,
                    });
                }
            }
            let last = if self.is(close + 1, ";") {
                close + 1
            } else {
                close
            };
            let signature = format!(
                "{name} -> {}",
                handler.clone().unwrap_or_else(|| "(inline handler)".into())
            );
            let entity = self.push(
                EntityKind::Endpoint,
                &name,
                None,
                index,
                last,
                None,
                signature,
                Vec::new(),
                facts,
            );
            self.entities[entity].route = Some(Route {
                verb: verb_upper,
                route,
                handler,
                framework: "express".into(),
            });
        }
    }

    /** Find SQL text in string and template literals; a template with ${...} or a '+'
     * concatenation is dynamic. Each statement becomes a query entity inside its enclosing
     * function (or named after the constant holding it), and the enclosing function gains a
     * 'queries' fact
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn queries(&mut self) {
        let mut found = Vec::new();
        let mut index = 0;
        while index < self.tokens.len() {
            let token = &self.tokens[index];
            if !matches!(token.kind, Kind::Str | Kind::Template) {
                index += 1;
                continue;
            }
            // Gather a '+' concatenation chain starting here
            let mut parts = Vec::new();
            let mut cursor = index;
            let mut dynamic = cursor > 0 && self.is(cursor - 1, "+");
            loop {
                let part = &self.tokens[cursor];
                match part.kind {
                    Kind::Str => parts.push(part.literal().unwrap_or_default().to_string()),
                    Kind::Template => {
                        let literal = part.literal().unwrap_or_default();
                        if part.dynamic {
                            dynamic = true;
                            parts.push(replace_interpolations(literal));
                        } else {
                            parts.push(literal.to_string());
                        }
                    }
                    _ => {
                        dynamic = true;
                        parts.push(" __DYNAMIC__ ".into());
                    }
                }
                if self.is(cursor + 1, "+") && cursor + 2 < self.tokens.len() {
                    dynamic = true;
                    cursor += 2;
                    // A member chain or call in the concatenation is one dynamic part
                    while self.ident(cursor)
                        && (self.is(cursor + 1, ".") || self.is(cursor + 1, "("))
                    {
                        cursor = if self.is(cursor + 1, "(") {
                            self.partner[cursor + 1].unwrap_or(cursor + 1)
                        } else {
                            cursor + 2
                        };
                    }
                } else {
                    break;
                }
            }
            let text = parts.join("");
            if sql::looks_like_sql(&text) {
                found.push((index, cursor, text, dynamic));
            }
            index = cursor + 1;
        }
        let mut ordinals: BTreeMap<String, u32> = BTreeMap::new();
        for (first, last, text, dynamic) in found {
            let offset = self.tokens[first].start;
            let enclosing = self
                .enclosing_function(offset)
                .map(|entity| (entity.qualified.clone(), entity.key()));
            // A constant holding the statement names it
            let constant = (first >= 2
                && self.is(first - 1, "=")
                && self.ident(first - 2)
                && first >= 3
                && matches!(
                    self.tokens[first - 3].text.as_str(),
                    "const" | "let" | "var"
                ))
            .then(|| self.tokens[first - 2].text.clone());
            let shape = sql::shape(&text, dynamic);
            let span = self.span(first, last);
            let (name, container) = match (&constant, &enclosing) {
                (Some(constant), None) => (constant.clone(), None),
                (_, Some((qualified, _))) => {
                    let ordinal = ordinals.entry(qualified.clone()).or_insert(0);
                    *ordinal += 1;
                    (format!("sql{}", *ordinal), Some(qualified.clone()))
                }
                (None, None) => {
                    let ordinal = ordinals.entry(String::new()).or_insert(0);
                    *ordinal += 1;
                    (format!("sql{}", *ordinal), None)
                }
            };
            let facts = sql::facts(&shape, &span);
            let signature = format!(
                "{} {}({})",
                shape.operation,
                if shape.tables.is_empty() {
                    "?".to_string()
                } else {
                    shape.tables.join(", ")
                },
                shape.parameters.join(", ")
            );
            let entity = self.push(
                EntityKind::Query,
                &name,
                container.as_deref(),
                first,
                last,
                None,
                signature,
                shape.parameters.clone(),
                facts,
            );
            self.entities[entity].syntax_fingerprint = sql::fingerprint(&text);
            self.entities[entity].shape_fingerprint = sql::fingerprint(&text);
            if let Some((_, key)) = &enclosing {
                let summary = format!(
                    "{} {}",
                    shape.operation,
                    if shape.dynamic && shape.tables.is_empty() {
                        "(composed at run time)".into()
                    } else {
                        shape.tables.join(", ")
                    }
                );
                if let Some(owner) = self.entities.iter_mut().find(|entity| entity.key() == *key) {
                    owner.facts.push(Fact {
                        kind: "queries".into(),
                        value: summary,
                        span: span.clone(),
                        resolution: if shape.dynamic {
                            Resolution::Partial
                        } else {
                            Resolution::Resolved
                        },
                        note: shape.uncertainty.clone(),
                    });
                }
            }
            self.entities[entity].sql = Some(shape);
        }
    }

    /** Find test cases in a test file: it('name', fn) and test('name', fn), qualified by their
     * describe blocks, with the calls their bodies make as 'references' facts
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn tests(&mut self) {
        let mut describes: Vec<(usize, String)> = Vec::new();
        let mut found = Vec::new();
        for index in 0..self.tokens.len() {
            describes.retain(|(close, _)| *close > index);
            let token = &self.tokens[index];
            if token.kind != Kind::Ident
                || !self.is(index + 1, "(")
                || (index > 0 && self.is(index - 1, "."))
            {
                continue;
            }
            let Some(title) = self
                .at(index + 2)
                .filter(|token| matches!(token.kind, Kind::Str | Kind::Template))
                .and_then(Token::literal)
            else {
                continue;
            };
            let Some(close) = self.partner[index + 1] else {
                continue;
            };
            match token.text.as_str() {
                "describe" => describes.push((close, title.to_string())),
                "it" | "test" => found.push((
                    index,
                    close,
                    title.to_string(),
                    describes
                        .iter()
                        .map(|(_, name)| name.clone())
                        .collect::<Vec<_>>(),
                )),
                _ => {}
            }
        }
        for (index, close, title, within) in found {
            let mut facts = Vec::new();
            let mut seen = BTreeSet::new();
            for at in index + 3..close {
                let token = &self.tokens[at];
                if token.kind == Kind::Ident
                    && self.is(at + 1, "(")
                    && !KEYWORDS.contains(&token.text.as_str())
                    && seen.insert(token.text.clone())
                {
                    facts.push(Fact {
                        kind: "references".into(),
                        value: token.text.clone(),
                        span: self.span(at, at),
                        resolution: Resolution::Resolved,
                        note: None,
                    });
                }
            }
            let signature = if within.is_empty() {
                title.clone()
            } else {
                format!("{} > {title}", within.join(" > "))
            };
            let last = if self.is(close + 1, ";") {
                close + 1
            } else {
                close
            };
            self.push(
                EntityKind::Test,
                &title,
                None,
                index,
                last,
                None,
                signature,
                Vec::new(),
                facts,
            );
        }
    }
}

/** Replace ${...} interpolations of a template literal with a dynamic marker
 * Input
    - literal: &str - template content
 * Output
    - String
*/
fn replace_interpolations(literal: &str) -> String {
    let mut output = String::with_capacity(literal.len());
    let mut depth = 0usize;
    let mut chars = literal.chars().peekable();
    while let Some(character) = chars.next() {
        if depth == 0 && character == '$' && chars.peek() == Some(&'{') {
            chars.next();
            depth = 1;
            output.push_str("__DYNAMIC__");
            continue;
        }
        if depth > 0 {
            match character {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            continue;
        }
        output.push(character);
    }
    output
}

/** Normalize an Express route: ':param' segments as '{param}', no doubled or trailing slashes
 * Input
    - route: &str - route as written
 * Output
    - String
*/
pub(crate) fn normalize_route(route: &str) -> String {
    let segments = route
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| match segment.strip_prefix(':') {
            Some(name) => format!("{{{}}}", name.trim_end_matches('?')),
            None => segment.to_string(),
        })
        .collect::<Vec<_>>();
    format!("/{}", segments.join("/"))
}

/** The identifiers a file uses as members or calls (for 'where used'): one entry per name and line
 * Input
    - path: &str - file
    - tokens: &[Token] - tokens
 * Output
    - Vec<(String, Span)>
*/
fn references(path: &str, tokens: &[Token]) -> Vec<(String, Span)> {
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Ident || KEYWORDS.contains(&token.text.as_str()) {
            continue;
        }
        let member = index > 0 && (tokens[index - 1].is(".") || tokens[index - 1].is("?."));
        let called = tokens.get(index + 1).is_some_and(|next| next.is("("));
        let constructed = index > 0 && tokens[index - 1].is("new");
        if (member || called || constructed) && seen.insert((token.text.clone(), token.line)) {
            found.push((
                token.text.clone(),
                Span {
                    path: path.into(),
                    start_line: token.line,
                    end_line: token.line,
                },
            ));
        }
    }
    found
}
