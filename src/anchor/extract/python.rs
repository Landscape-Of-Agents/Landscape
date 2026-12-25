// Typed facts for Python, added to what the lexical adapter finds (functions and methods through
// governance::flows). The entities keep the lexical adapter's identity (name, qualified name,
// signature, fingerprints, analyzer), so anchors bound to Python code are not disturbed; this file
// only fills in what was missing:
//
//   params      a function's parameters (self and cls left out)
//   calls       member chains and bare calls ("service.can_escalate", "self." dropped like "this.")
//   reads       a parameter's or self's attribute used as a value ("ticket.created_at")
//   writes      a parameter's or self's attribute assigned ("ticket.updated_at = ...")
//   references  in a test function (test_* in a test file), the names it calls
//   routes      Flask and FastAPI decorators (@app.get("/x"), @bp.route("/x", methods=["POST"]))
//
// Every fact is read from one token span and keeps its line. Strings and comments are skipped, so a
// call inside a string is never a fact.

use std::collections::BTreeSet;

use super::{Fact, Resolution, Span};

/** What a Python token is
 * Variants
    - Ident - a name or keyword
    - Str - a string literal (prefixes and triple quotes included)
    - Num - a number
    - Op - an operator or delimiter
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PyKind {
    Ident,
    Str,
    Num,
    Op,
}

/** One Python token
 * Fields
    - text: String - its text (a string keeps its quotes)
    - kind: PyKind - what it is
    - line: usize - 1-based line it starts on
*/
#[derive(Debug, Clone)]
pub(crate) struct PyToken {
    pub(crate) text: String,
    pub(crate) kind: PyKind,
    pub(crate) line: usize,
}

impl PyToken {
    /** Report whether the token is an operator with this text
     * Input
        - text: &str - operator
     * Output
        - bool
    */
    fn is(&self, text: &str) -> bool {
        self.kind == PyKind::Op && self.text == text
    }

    /** The value of a string literal without prefix and quotes, if the token is one
     * Input
        - None (uses self)
     * Output
        - Option<String>
    */
    pub(crate) fn literal(&self) -> Option<String> {
        if self.kind != PyKind::Str {
            return None;
        }
        let body = self.text.trim_start_matches(|character: char| character.is_ascii_alphabetic());
        for quote in ["\"\"\"", "'''", "\"", "'"] {
            if let Some(inner) = body.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote)) {
                return Some(inner.to_string());
            }
        }
        None
    }
}

/** Python keywords (never a call or a parameter) */
const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield", "match", "case",
];

/** Operators of more than one character, longest first */
const OPERATORS: &[&str] = &[
    "**=", "//=", ">>=", "<<=", "...", "->", ":=", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=",
    "%=", "&=", "|=", "^=", "**", "//", "<<", ">>",
];

/** Assignment operators: a member chain followed by one is written */
const ASSIGNMENTS: &[&str] = &[
    "=", "+=", "-=", "*=", "/=", "//=", "%=", "**=", "&=", "|=", "^=", ">>=", "<<=",
];

/** Split Python source into tokens, skipping comments and whitespace
 * Input
    - text: &str - source
 * Output
    - Vec<PyToken>
*/
pub(crate) fn tokenize(text: &str) -> Vec<PyToken> {
    let chars = text.chars().collect::<Vec<_>>();
    let mut tokens = Vec::new();
    let mut line = 1;
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character == '\n' {
            line += 1;
            index += 1;
            continue;
        }
        if character.is_whitespace() || character == '\\' {
            index += 1;
            continue;
        }
        if character == '#' {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        // A string, with an optional prefix (r, b, f, u, rb, ...)
        let mut prefix = 0;
        while prefix < 2
            && index + prefix < chars.len()
            && "rbfuRBFU".contains(chars[index + prefix])
        {
            prefix += 1;
        }
        let quote_at = index + prefix;
        if quote_at < chars.len()
            && (chars[quote_at] == '"' || chars[quote_at] == '\'')
            && (prefix == 0 || !chars.get(index.wrapping_sub(1)).is_some_and(|c| c.is_alphanumeric() || *c == '_'))
        {
            let quote = chars[quote_at];
            let triple = chars.get(quote_at + 1) == Some(&quote) && chars.get(quote_at + 2) == Some(&quote);
            let start = index;
            let start_line = line;
            let mut cursor = quote_at + if triple { 3 } else { 1 };
            while cursor < chars.len() {
                if chars[cursor] == '\\' {
                    cursor += 2;
                    continue;
                }
                if chars[cursor] == '\n' {
                    line += 1;
                    if !triple {
                        break;
                    }
                }
                if chars[cursor] == quote
                    && (!triple
                        || (chars.get(cursor + 1) == Some(&quote) && chars.get(cursor + 2) == Some(&quote)))
                {
                    cursor += if triple { 3 } else { 1 };
                    break;
                }
                cursor += 1;
            }
            let end = cursor.min(chars.len());
            tokens.push(PyToken { text: chars[start..end].iter().collect(), kind: PyKind::Str, line: start_line });
            index = end;
            continue;
        }
        if character.is_alphabetic() || character == '_' {
            let start = index;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_') {
                index += 1;
            }
            tokens.push(PyToken { text: chars[start..index].iter().collect(), kind: PyKind::Ident, line });
            continue;
        }
        if character.is_ascii_digit() {
            let start = index;
            while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '.' || chars[index] == '_') {
                index += 1;
            }
            tokens.push(PyToken { text: chars[start..index].iter().collect(), kind: PyKind::Num, line });
            continue;
        }
        let rest = chars[index..chars.len().min(index + 3)].iter().collect::<String>();
        let operator = OPERATORS.iter().find(|operator| rest.starts_with(**operator)).map_or_else(|| character.to_string(), |operator| (*operator).to_string());
        index += operator.chars().count();
        tokens.push(PyToken { text: operator, kind: PyKind::Op, line });
    }
    tokens
}

/** Parameters and facts of one function
 * Fields
    - params: Vec<String> - parameter names (self and cls left out)
    - facts: Vec<Fact> - params, calls, reads, writes, and (for a test) references
*/
#[derive(Debug, Default)]
pub(crate) struct Facts {
    pub(crate) params: Vec<String>,
    pub(crate) facts: Vec<Fact>,
}

/** Read the parameters and facts of the function defined on a line
 * Input
    - path: &str - file
    - tokens: &[PyToken] - the file's tokens
    - start_line, end_line: usize - the function's lines
    - test: bool - the function is a test case (its calls are also references)
 * Output
    - Facts
*/
pub(crate) fn facts(path: &str, tokens: &[PyToken], start_line: usize, end_line: usize, test: bool) -> Facts {
    let mut out = Facts::default();
    let Some(def) = tokens.iter().position(|token| token.line == start_line && token.kind == PyKind::Ident && token.text == "def") else {
        return out;
    };
    let last = tokens.iter().rposition(|token| token.line <= end_line).unwrap_or(def);
    let span = |line: usize| Span { path: path.into(), start_line: line, end_line: line };
    let mut seen = BTreeSet::new();
    let mut add = |facts: &mut Vec<Fact>, kind: &str, value: String, line: usize| {
        if seen.insert((kind.to_string(), value.clone())) {
            facts.push(Fact { kind: kind.into(), value, span: span(line), resolution: Resolution::Resolved, note: None });
        }
    };
    // The parameter list: names right after '(' or ',' at depth one
    let mut cursor = def + 2;
    if tokens.get(cursor).is_some_and(|token| token.is("(")) {
        let mut depth = 0;
        let mut expecting = true;
        while cursor <= last {
            let token = &tokens[cursor];
            if token.is("(") || token.is("[") || token.is("{") {
                depth += 1;
                expecting = depth == 1;
            } else if token.is(")") || token.is("]") || token.is("}") {
                depth -= 1;
                if depth == 0 {
                    cursor += 1;
                    break;
                }
            } else if depth == 1 && token.is(",") {
                expecting = true;
            } else if depth == 1 && (token.is("*") || token.is("**") || token.is("/")) {
                // *args, **kwargs: the name follows
            } else if depth == 1 && expecting && token.kind == PyKind::Ident {
                expecting = false;
                if token.text != "self" && token.text != "cls" {
                    out.params.push(token.text.clone());
                    add(&mut out.facts, "param", token.text.clone(), token.line);
                }
            } else if depth == 1 {
                expecting = false;
            }
            cursor += 1;
        }
    }
    // The body: after the ':' that ends the header
    while cursor <= last && !tokens[cursor].is(":") {
        cursor += 1;
    }
    let params = out.params.iter().cloned().collect::<BTreeSet<_>>();
    let mut index = cursor + 1;
    while index <= last {
        let token = &tokens[index];
        let after_dot = index > 0 && tokens[index - 1].is(".");
        if token.kind != PyKind::Ident || after_dot || KEYWORDS.contains(&token.text.as_str()) {
            index += 1;
            continue;
        }
        let previous_def = index > 0 && tokens[index - 1].kind == PyKind::Ident && (tokens[index - 1].text == "def" || tokens[index - 1].text == "class");
        // A member chain: base.a.b
        let mut chain = vec![token.text.clone()];
        let mut end = index;
        while end + 2 <= last && tokens[end + 1].is(".") && tokens[end + 2].kind == PyKind::Ident {
            chain.push(tokens[end + 2].text.clone());
            end += 2;
        }
        let called = tokens.get(end + 1).is_some_and(|next| next.is("("));
        if test && called && end <= last {
            add(&mut out.facts, "references", chain.last().cloned().unwrap_or_default(), tokens[end].line);
        }
        if chain.len() > 1 {
            let base = chain[0].as_str();
            let is_self = base == "self";
            let display = if is_self { chain[1..].join(".") } else { chain.join(".") };
            if called {
                add(&mut out.facts, "calls", display, token.line);
            } else if is_self || params.contains(base) {
                let assigned = tokens.get(end + 1).is_some_and(|next| next.kind == PyKind::Op && ASSIGNMENTS.contains(&next.text.as_str()));
                // A self attribute keeps its receiver so the field reads as self.x
                let value = if is_self { format!("self.{display}") } else { display };
                add(&mut out.facts, if assigned { "writes" } else { "reads" }, value, token.line);
            }
        } else if called && !previous_def {
            add(&mut out.facts, "calls", token.text.clone(), token.line);
        }
        index = end + 1;
    }
    out
}

/** A web route registered by a decorator right above a function
 * Fields
    - verb: String - GET, POST, ...
    - route: String - normalized ("{id}" for "<int:id>")
    - framework: String - flask or fastapi
    - line: usize - the decorator's line
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PyRoute {
    pub(crate) verb: String,
    pub(crate) route: String,
    pub(crate) framework: String,
    pub(crate) line: usize,
}

/** The routes the decorators directly above a function register
 * Input
    - tokens: &[PyToken] - the file's tokens
    - start_line: usize - the function's 'def' line
 * Output
    - Vec<PyRoute>
*/
pub(crate) fn routes(tokens: &[PyToken], start_line: usize) -> Vec<PyRoute> {
    let mut found = Vec::new();
    let Some(def) = tokens.iter().position(|token| token.line == start_line && token.kind == PyKind::Ident && (token.text == "def" || token.text == "async")) else {
        return found;
    };
    // Walk back over decorators: '@' name ('.' name)* ( ... )
    let mut lines = tokens[..def].iter().rev().map(|token| token.line).collect::<Vec<_>>();
    lines.dedup();
    for line in lines {
        let on_line = tokens.iter().enumerate().filter(|(_, token)| token.line == line).collect::<Vec<_>>();
        let Some((first, token)) = on_line.first() else { break };
        if !token.is("@") {
            break;
        }
        let mut cursor = first + 1;
        let mut names = Vec::new();
        while cursor < def && tokens[cursor].kind == PyKind::Ident {
            names.push(tokens[cursor].text.clone());
            if tokens.get(cursor + 1).is_some_and(|next| next.is(".")) {
                cursor += 2;
            } else {
                cursor += 1;
                break;
            }
        }
        let Some(method) = names.last().map(String::as_str) else { continue };
        if names.len() < 2 || !tokens.get(cursor).is_some_and(|next| next.is("(")) {
            continue;
        }
        let Some(path) = tokens.get(cursor + 1).and_then(PyToken::literal) else { continue };
        let (verbs, framework) = match method {
            "get" | "post" | "put" | "patch" | "delete" | "head" | "options" => (vec![method.to_ascii_uppercase()], if names.len() == 2 { "fastapi" } else { "flask" }),
            "route" | "api_route" => {
                // methods=["POST", ...] among the arguments, GET by default
                let mut verbs = Vec::new();
                let mut inner = cursor + 2;
                let mut depth = 1;
                let mut in_methods = false;
                while inner < def && depth > 0 {
                    let item = &tokens[inner];
                    if item.is("(") || item.is("[") {
                        depth += 1;
                    } else if item.is(")") || item.is("]") {
                        depth -= 1;
                        if in_methods && depth == 1 {
                            in_methods = false;
                        }
                    } else if item.kind == PyKind::Ident && item.text == "methods" {
                        in_methods = true;
                    } else if in_methods {
                        if let Some(verb) = item.literal() {
                            verbs.push(verb.to_ascii_uppercase());
                        }
                    }
                    inner += 1;
                }
                if verbs.is_empty() {
                    verbs.push("GET".into());
                }
                (verbs, if method == "api_route" { "fastapi" } else { "flask" })
            }
            _ => continue,
        };
        for verb in verbs {
            found.push(PyRoute { verb, route: normalize(&path), framework: framework.into(), line });
        }
    }
    found.reverse();
    found
}

/** Normalize a Flask or FastAPI route: '<int:id>' and '<id>' as '{id}', no doubled or trailing
 * slashes
 * Input
    - route: &str - as written
 * Output
    - String
*/
fn normalize(route: &str) -> String {
    let segments = route
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| match segment.strip_prefix('<').and_then(|rest| rest.strip_suffix('>')) {
            Some(inner) => format!("{{{}}}", inner.rsplit(':').next().unwrap_or(inner)),
            None => segment.to_string(),
        })
        .collect::<Vec<_>>();
    format!("/{}", segments.join("/"))
}
