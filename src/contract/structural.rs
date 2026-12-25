// Structural evidence: every modeled path from a flow's entries to the protected operation, over a
// bounded subset of JavaScript and TypeScript. Functions are found by declaration ('function f',
// 'const f = (...) =>', methods), entries are the registered callbacks at a file's top level and the
// functions nothing in scope calls, and calls are followed by inlining with the arguments
// substituted, so a check proven inside a helper counts in its caller. A check counts only on the
// branch where its result was tested (a call whose result is ignored proves nothing), only for the
// same arguments (a check on another ticket or level does not count), and only until a declared
// state change on that subject. Early returns, throws, try/catch, '&&' and '||' are modeled; loops,
// switch statements, computed calls, callbacks and recursion that may reach the operation are coverage
// gaps, never passes. The shortest violating path is the witness, with its source lines.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::anchor::extract::lexer::{partners, tokenize, Kind, Token};

use super::model::Step;

/** Keywords that look like a call but are not one */
const NOT_CALLS: &[&str] = &[
    "if",
    "for",
    "while",
    "switch",
    "catch",
    "function",
    "return",
    "typeof",
    "await",
    "new",
    "do",
    "else",
    "delete",
    "void",
    "yield",
    "in",
    "of",
    "instanceof",
    "super",
    "import",
    "constructor",
];

/** Words that start a statement, used to end an expression without a ';' */
const STATEMENT_WORDS: &[&str] = &[
    "if", "return", "const", "let", "var", "throw", "for", "while", "do", "switch", "try",
    "function", "class",
];

/** Most states kept at one program point before the analysis reports a path-limit gap */
const MAX_STATES: usize = 64;

/** Deepest chain of inlined calls */
const MAX_DEPTH: usize = 12;

/** Most statement evaluations in one analysis */
const MAX_WORK: usize = 200_000;

/** A source file of the analyzed scope
 * Fields
    - path: String - repository path
    - tokens: Vec<Token> - tokens (comments dropped)
    - partner: Vec<Option<usize>> - matching brackets
    - aliases: HashMap<String, String> - file-level aliases (const b = a; const { a: b } = ...)
*/
struct Source {
    path: String,
    tokens: Vec<Token>,
    partner: Vec<Option<usize>>,
    aliases: HashMap<String, String>,
}

/** A function found in the scope
 * Fields
    - name: String - its name ("" for an anonymous callback)
    - file: usize - index of its source
    - params: Vec<String> - parameter names (a destructured parameter is "{}")
    - start: usize - first token of the function (where an expression scan skips it)
    - body: (usize, usize) - token range of the body, braces excluded
    - expression: bool - an arrow function with an expression body
    - line: usize - 1-based line
    - top_level: bool - not inside another function
*/
struct Function {
    name: String,
    file: usize,
    params: Vec<String>,
    start: usize,
    body: (usize, usize),
    expression: bool,
    line: usize,
    top_level: bool,
}

/** What the analysis looks for
 * Fields
    - op: String - the protected operation
    - checks: BTreeSet<String> - the checks rules require (atomic: their result is a fact)
    - invalidators: BTreeSet<String> - state changes that invalidate checks on their arguments
    - preserve: Vec<String> - fields that must never be assigned
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Spec {
    pub(crate) op: String,
    pub(crate) checks: BTreeSet<String>,
    pub(crate) invalidators: BTreeSet<String>,
    pub(crate) preserve: Vec<String>,
}

/** A check result established on a path
 * Fields
    - name: String - the check
    - args: Vec<String> - its arguments, normalized and substituted to the entry's terms
    - value: bool - the result on this path
    - file: String - where it was tested
    - line: usize - line
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fact {
    pub(crate) name: String,
    pub(crate) args: Vec<String>,
    pub(crate) value: bool,
    pub(crate) file: String,
    pub(crate) line: usize,
}

/** A modeled path reaching the protected operation
 * Fields
    - root: String - the entry it starts at
    - root_file: String - the entry's file
    - args: Vec<String> - the operation's arguments in the entry's terms
    - facts: Vec<Fact> - checks established on the path
    - path: Vec<Step> - the steps, from the entry to the call
*/
#[derive(Debug, Clone)]
pub(crate) struct Arrival {
    pub(crate) root: String,
    pub(crate) root_file: String,
    pub(crate) args: Vec<String>,
    pub(crate) facts: Vec<Fact>,
    pub(crate) path: Vec<Step>,
}

/** A place the analysis cannot model, so a pass cannot be claimed
 * Fields
    - code: String - DYNAMIC_DISPATCH, LOOP_REACHES_OPERATION, CALLBACK_REACHES_OPERATION, ...
    - message: String - what is unknown
    - evidence: String - the evidence that would settle it
    - path: Vec<Step> - how the analysis got there
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gap {
    pub(crate) code: String,
    pub(crate) message: String,
    pub(crate) evidence: String,
    pub(crate) path: Vec<Step>,
}

/** A write to a field that must be preserved
 * Fields
    - field: String - the field
    - step: Step - where it is written
*/
#[derive(Debug, Clone)]
pub(crate) struct Write {
    pub(crate) field: String,
    pub(crate) step: Step,
}

/** The structural analysis of one scope
 * Fields
    - files: usize - files analyzed
    - functions: usize - functions found
    - roots: Vec<String> - the entries analyzed
    - op_defined: bool - the protected operation is defined in scope
    - defined: BTreeSet<String> - every function name defined in scope
    - arrivals: Vec<Arrival> - modeled paths reaching the operation
    - gaps: Vec<Gap> - coverage gaps
    - writes: Vec<Write> - writes to preserved fields
    - limitations: Vec<String> - what the model does not cover
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Analysis {
    pub(crate) files: usize,
    pub(crate) functions: usize,
    pub(crate) roots: Vec<String>,
    pub(crate) op_defined: bool,
    pub(crate) defined: BTreeSet<String>,
    pub(crate) arrivals: Vec<Arrival>,
    pub(crate) gaps: Vec<Gap>,
    pub(crate) writes: Vec<Write>,
    pub(crate) limitations: Vec<String>,
}

/** A statement of the modeled subset (token ranges are end-exclusive)
 * Variants
    - Expr - an expression statement
    - Decl - const/let/var NAME = EXPR (pattern declarations bind "{}")
    - Assign - NAME = EXPR, or a member write
    - If - a condition and its branches
    - Return - return [EXPR]
    - Throw - throw EXPR
    - Block - { ... }
    - Try - try, catch, finally
    - Opaque - a loop or switch (a gap if it may reach the operation)
*/
#[derive(Debug, Clone)]
enum Stmt {
    Expr(usize, usize),
    Decl(String, Option<(usize, usize)>),
    Assign(String, (usize, usize)),
    If((usize, usize), Vec<Stmt>, Vec<Stmt>),
    Return(Option<(usize, usize)>, usize),
    Throw((usize, usize), usize),
    Block(Vec<Stmt>),
    Try(Vec<Stmt>, Option<Vec<Stmt>>, Option<(usize, usize)>, usize),
    Opaque(&'static str, (usize, usize), usize),
}

/** What a name is bound to on a path
 * Variants
    - Expr - a value, as normalized text in the entry's terms
    - Call - the result of a check call
    - Bool - a literal boolean
    - Func - another name for a function
    - Opaque - unknown (never matches anything)
*/
#[derive(Debug, Clone, PartialEq, Eq)]
enum Bind {
    Expr(String),
    Call(String, Vec<String>),
    Bool(bool),
    Func(String),
    Opaque(String),
}

/** The value a path returns
 * Variants
    - Call - a check's result
    - Bool - a literal
    - Other - anything else
*/
#[derive(Debug, Clone)]
enum Ret {
    Call(String, Vec<String>),
    Bool(bool),
    Other,
}

/** One path's state
 * Fields
    - facts: Vec<Fact> - established checks
    - env: HashMap<String, Bind> - the current function's bindings
    - path: Vec<Step> - steps so far
*/
#[derive(Debug, Clone)]
struct St {
    facts: Vec<Fact>,
    env: HashMap<String, Bind>,
    path: Vec<Step>,
}

/** The outcomes of a statement list
 * Fields
    - fall: Vec<St> - paths that continue after it
    - ret: Vec<(St, Ret)> - paths that returned
    - throw: Vec<St> - paths that threw
*/
#[derive(Debug, Default)]
struct Flow {
    fall: Vec<St>,
    ret: Vec<(St, Ret)>,
    throw: Vec<St>,
}

/** A call site
 * Fields
    - name: String - callee name ("" for a computed callee)
    - open: usize - its '('
    - close: usize - its ')'
    - line: usize - line
    - dynamic: bool - a computed or otherwise unresolvable callee
*/
#[derive(Debug, Clone)]
struct Site {
    name: String,
    open: usize,
    close: usize,
    line: usize,
    dynamic: bool,
}

/** The model of a scope and the interpreter's working state
 * Fields
    - sources: Vec<Source> - files
    - functions: Vec<Function> - functions
    - by_name: HashMap<String, Vec<usize>> - functions by name
    - starts: Vec<HashMap<usize, usize>> - per file, the first token of each function to its index
    - spec: Spec - what is looked for
    - reaches: Vec<bool> - per function, may reach the operation
    - relevant: Vec<bool> - per function, calls a check, the operation, a state change, or a
      function that does
    - value_ref: bool - the operation (or a function reaching it) is used as a value, so a computed
      call may reach it
    - bodies: HashMap<usize, Vec<Stmt>> - parsed bodies
    - stack: Vec<usize> - functions being inlined
    - work: usize - statements evaluated
    - out: Analysis - the result
    - root: (String, String) - the entry being analyzed and its file
*/
struct Model {
    sources: Vec<Source>,
    functions: Vec<Function>,
    by_name: HashMap<String, Vec<usize>>,
    starts: Vec<HashMap<usize, usize>>,
    spec: Spec,
    reaches: Vec<bool>,
    relevant: Vec<bool>,
    value_ref: bool,
    bodies: HashMap<usize, Vec<Stmt>>,
    stack: Vec<usize>,
    work: usize,
    out: Analysis,
    root: (String, String),
}

/** Analyze source files for one contract
 * Input
    - files: &[(String, String)] - (repository path, text) of the scope's JavaScript and TypeScript
    - spec: &Spec - what to look for
 * Output
    - Analysis
*/
pub(crate) fn analyze(files: &[(String, String)], spec: &Spec) -> Analysis {
    let sources = files
        .iter()
        .map(|(path, text)| {
            let tokens = tokenize(text);
            let partner = partners(&tokens);
            Source {
                path: path.clone(),
                tokens,
                partner,
                aliases: HashMap::new(),
            }
        })
        .collect::<Vec<_>>();
    let mut model = Model {
        starts: vec![HashMap::new(); sources.len()],
        sources,
        functions: Vec::new(),
        by_name: HashMap::new(),
        spec: spec.clone(),
        reaches: Vec::new(),
        relevant: Vec::new(),
        value_ref: false,
        bodies: HashMap::new(),
        stack: Vec::new(),
        work: 0,
        out: Analysis::default(),
        root: (String::new(), String::new()),
    };
    for file in 0..model.sources.len() {
        model.discover(file);
        model.file_aliases(file);
    }
    model.mark_top_level();
    for (index, function) in model.functions.iter().enumerate() {
        if !function.name.is_empty() {
            model
                .by_name
                .entry(function.name.clone())
                .or_default()
                .push(index);
        }
    }
    model.out.files = model.sources.len();
    model.out.functions = model.functions.len();
    model.out.defined = model.by_name.keys().cloned().collect();
    model.out.op_defined = model.by_name.contains_key(&spec.op);
    model.propagate();
    model.preserved_writes();
    model.out.limitations = vec![
        "calls resolve by function name within the contract's scope; code outside the scope is an external boundary".into(),
        "entries are the callbacks registered at a file's top level and the functions nothing in scope calls".into(),
        "template-literal interpolations, getters, and generated code are not modeled".into(),
    ];
    // Entries: top-level callbacks, and named functions nothing in scope calls (the operation and
    // the checks are atomic and never entries)
    let called = model.called_names();
    let mut roots = Vec::new();
    for (index, function) in model.functions.iter().enumerate() {
        let atomic = function.name == spec.op
            || spec.checks.contains(&function.name)
            || spec.invalidators.contains(&function.name);
        let entry = if function.name.is_empty() {
            function.top_level
        } else {
            !atomic && !called.contains(&function.name)
        };
        if entry && model.reaches[index] {
            roots.push(index);
        }
    }
    for index in roots {
        let function = &model.functions[index];
        let label = if function.name.is_empty() {
            format!(
                "callback at {}:{}",
                model.sources[function.file].path, function.line
            )
        } else {
            function.name.clone()
        };
        model.out.roots.push(label.clone());
        model.root = (label.clone(), model.sources[function.file].path.clone());
        let mut env = HashMap::new();
        for param in &function.params {
            env.insert(param.clone(), Bind::Expr(param.clone()));
        }
        let state = St {
            facts: Vec::new(),
            env,
            path: vec![Step {
                file: model.sources[function.file].path.clone(),
                line: function.line,
                symbol: label,
                note: "entry".into(),
            }],
        };
        model.stack.push(index);
        let _ = model.run_function(index, state);
        model.stack.pop();
    }
    model.out.gaps.sort_by(|left, right| {
        (left.path.len(), &left.code, &left.message).cmp(&(
            right.path.len(),
            &right.code,
            &right.message,
        ))
    });
    model
        .out
        .gaps
        .dedup_by(|left, right| left.code == right.code && left.message == right.message);
    model.out
}

/** Join tokens into normalized text
 * Input
    - parts: &[String] - token texts
 * Output
    - String
*/
fn compact(parts: &[String]) -> String {
    let mut text = parts.join(" ");
    for (from, to) in [
        (" . ", "."),
        (" ?. ", "?."),
        ("( ", "("),
        (" )", ")"),
        (" ,", ","),
        ("[ ", "["),
        (" ]", "]"),
        (" (", "("),
    ] {
        text = text.replace(from, to);
    }
    text
}

impl Model {
    /** Find the functions of a file
     * Input
        - file: usize - source index
     * Output
        - None (adds to self.functions)
    */
    fn discover(&mut self, file: usize) {
        let source = &self.sources[file];
        let tokens = &source.tokens;
        let partner = &source.partner;
        let mut enclosing = vec![None; tokens.len()];
        let mut stack: Vec<usize> = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            enclosing[index] = stack.last().copied();
            if token.kind == Kind::Punct {
                match token.text.as_str() {
                    "(" | "[" | "{" => stack.push(index),
                    ")" | "]" | "}" => {
                        stack.pop();
                    }
                    _ => {}
                }
            }
        }
        let text = |index: usize| tokens.get(index).map_or("", |token| token.text.as_str());
        let mut found = Vec::new();
        for index in 0..tokens.len() {
            let token = &tokens[index];
            if token.kind == Kind::Ident && token.text == "function" {
                let mut at = index + 1;
                if text(at) == "*" {
                    at += 1;
                }
                let mut name = String::new();
                if tokens
                    .get(at)
                    .is_some_and(|token| token.kind == Kind::Ident)
                    && text(at) != "("
                {
                    name = text(at).to_string();
                    at += 1;
                }
                if text(at) != "(" {
                    continue;
                }
                let Some(close) = partner[at] else { continue };
                let Some(open) = (close + 1..tokens.len()).find(|&i| text(i) == "{") else {
                    continue;
                };
                let Some(end) = partner[open] else { continue };
                if name.is_empty() {
                    name = assigned_name(tokens, index);
                }
                let start = if index > 0 && text(index - 1) == "async" {
                    index - 1
                } else {
                    index
                };
                found.push((
                    name,
                    params(tokens, at, close),
                    start,
                    (open + 1, end),
                    false,
                    token.line,
                ));
            } else if token.kind == Kind::Punct && token.text == "=>" && index > 0 {
                let (params_start, params_list) = if text(index - 1) == ")" {
                    let Some(open) = partner[index - 1] else {
                        continue;
                    };
                    (open, params(tokens, open, index - 1))
                } else if tokens[index - 1].kind == Kind::Ident {
                    (index - 1, vec![text(index - 1).to_string()])
                } else {
                    continue;
                };
                let start = if params_start > 0 && text(params_start - 1) == "async" {
                    params_start - 1
                } else {
                    params_start
                };
                let name = assigned_name(tokens, start);
                if text(index + 1) == "{" {
                    let Some(end) = partner[index + 1] else {
                        continue;
                    };
                    found.push((
                        name,
                        params_list,
                        start,
                        (index + 2, end),
                        false,
                        tokens[start].line,
                    ));
                } else {
                    let end = expression_end(tokens, partner, index + 1, tokens.len());
                    found.push((
                        name,
                        params_list,
                        start,
                        (index + 1, end),
                        true,
                        tokens[start].line,
                    ));
                }
            } else if token.kind == Kind::Ident
                && !NOT_CALLS.contains(&token.text.as_str())
                && text(index + 1) == "("
                && enclosing[index].is_some_and(|open| text(open) == "{")
                && (index == 0
                    || matches!(
                        text(index - 1),
                        "{" | "}" | ";" | "," | "async" | "static" | "get" | "set" | "*"
                    ))
            {
                let Some(close) = partner[index + 1] else {
                    continue;
                };
                let after = if text(close + 1) == ":" {
                    (close + 1..tokens.len()).find(|&i| text(i) == "{")
                } else {
                    Some(close + 1).filter(|&i| text(i) == "{")
                };
                let Some(open) = after else { continue };
                let Some(end) = partner[open] else { continue };
                found.push((
                    token.text.clone(),
                    params(tokens, index + 1, close),
                    index,
                    (open + 1, end),
                    false,
                    token.line,
                ));
            }
        }
        for (name, params, start, body, expression, line) in found {
            self.starts[file].insert(start, self.functions.len());
            self.functions.push(Function {
                name,
                file,
                params,
                start,
                body,
                expression,
                line,
                top_level: true,
            });
        }
    }

    /** Record a file's top-level aliases: const b = a; and const { a: b } = require(...)
     * Input
        - file: usize - source index
     * Output
        - None
    */
    fn file_aliases(&mut self, file: usize) {
        let tokens = &self.sources[file].tokens;
        let partner = &self.sources[file].partner;
        let mut aliases = HashMap::new();
        let mut index = 0;
        while index < tokens.len() {
            if matches!(tokens[index].text.as_str(), "const" | "let" | "var") {
                let next = index + 1;
                if tokens.get(next).is_some_and(|token| token.text == "{") {
                    if let Some(close) = partner[next] {
                        // { a: b, c } - b names a
                        let mut at = next + 1;
                        while at + 2 < close {
                            if tokens[at].kind == Kind::Ident
                                && tokens[at + 1].text == ":"
                                && tokens[at + 2].kind == Kind::Ident
                            {
                                aliases
                                    .insert(tokens[at + 2].text.clone(), tokens[at].text.clone());
                                at += 3;
                            } else {
                                at += 1;
                            }
                        }
                        index = close;
                    }
                } else if tokens.get(next + 1).is_some_and(|token| token.text == "=")
                    && tokens
                        .get(next + 2)
                        .is_some_and(|token| token.kind == Kind::Ident)
                    && tokens.get(next + 3).is_some_and(|token| token.text == ";")
                {
                    aliases.insert(tokens[next].text.clone(), tokens[next + 2].text.clone());
                }
            }
            index += 1;
        }
        self.sources[file].aliases = aliases;
    }

    /** Mark the functions nested in another function as not top-level
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn mark_top_level(&mut self) {
        let ranges = self
            .functions
            .iter()
            .map(|function| (function.file, function.start, function.body.1))
            .collect::<Vec<_>>();
        for function in &mut self.functions {
            function.top_level = !ranges.iter().any(|&(file, start, end)| {
                file == function.file && start < function.start && function.start < end
            });
        }
    }

    /** Resolve a callee name through the file's aliases
     * Input
        - file: usize - source
        - name: &str - name as called
     * Output
        - String
    */
    fn resolve(&self, file: usize, name: &str) -> String {
        self.sources[file]
            .aliases
            .get(name)
            .cloned()
            .unwrap_or_else(|| name.to_string())
    }

    /** The call sites in a token range, inner calls first, skipping nested functions
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens
     * Output
        - (Vec<Site>, Vec<usize>) the calls and the nested functions met
    */
    fn sites(&self, file: usize, range: (usize, usize)) -> (Vec<Site>, Vec<usize>) {
        let source = &self.sources[file];
        let tokens = &source.tokens;
        let mut sites = Vec::new();
        let mut nested = Vec::new();
        let mut index = range.0;
        while index < range.1 {
            if let Some(&function) = self.starts[file].get(&index) {
                nested.push(function);
                index = self.functions[function].body.1 + 1;
                continue;
            }
            let token = &tokens[index];
            let next = tokens.get(index + 1).map(|token| token.text.as_str());
            let open = if next == Some("(") {
                Some(index + 1)
            } else if next == Some("?.")
                && tokens.get(index + 2).is_some_and(|token| token.text == "(")
            {
                Some(index + 2)
            } else {
                None
            };
            if let Some(open) = open {
                let close = source.partner[open].unwrap_or(open);
                let previous = index.checked_sub(1).map(|at| tokens[at].text.as_str());
                if token.kind == Kind::Ident
                    && !NOT_CALLS.contains(&token.text.as_str())
                    && previous != Some("new")
                    && previous != Some("function")
                {
                    sites.push(Site {
                        name: self.resolve(file, &token.text),
                        open,
                        close,
                        line: token.line,
                        dynamic: false,
                    });
                } else if token.text == "]" || (token.text == ")" && next == Some("?.")) {
                    sites.push(Site {
                        name: String::new(),
                        open,
                        close,
                        line: token.line,
                        dynamic: true,
                    });
                }
            }
            index += 1;
        }
        sites.sort_by_key(|site| site.close);
        (sites, nested)
    }

    /** The names called anywhere in scope
     * Input
        - None (uses self)
     * Output
        - BTreeSet<String>
    */
    fn called_names(&self) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        for file in 0..self.sources.len() {
            let tokens = &self.sources[file].tokens;
            for index in 0..tokens.len() {
                if tokens[index].kind == Kind::Ident
                    && tokens.get(index + 1).is_some_and(|token| token.text == "(")
                    && !self.starts[file].contains_key(&index)
                    && index
                        .checked_sub(1)
                        .is_none_or(|at| tokens[at].text != "function")
                {
                    names.insert(self.resolve(file, &tokens[index].text));
                }
            }
        }
        names
    }

    /** Compute which functions may reach the operation and which are relevant, and whether the
     * operation is used as a value
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn propagate(&mut self) {
        let count = self.functions.len();
        let mut calls = vec![Vec::new(); count];
        let mut dynamic = vec![false; count];
        let mut nested_of = vec![Vec::new(); count];
        for (index, function) in self.functions.iter().enumerate() {
            let (sites, nested) = self.sites(function.file, function.body);
            dynamic[index] = sites.iter().any(|site| site.dynamic);
            calls[index] = sites
                .into_iter()
                .filter(|site| !site.dynamic)
                .map(|site| site.name)
                .collect::<Vec<_>>();
            nested_of[index] = nested;
        }
        let spec_names = |name: &str| {
            name == self.spec.op
                || self.spec.checks.contains(name)
                || self.spec.invalidators.contains(name)
        };
        let mut reaches = (0..count)
            .map(|index| calls[index].contains(&self.spec.op))
            .collect::<Vec<_>>();
        let mut relevant = (0..count)
            .map(|index| calls[index].iter().any(|name| spec_names(name)))
            .collect::<Vec<_>>();
        let atomic = |name: &str| spec_names(name);
        loop {
            let mut changed = false;
            for index in 0..count {
                if atomic(&self.functions[index].name) {
                    continue;
                }
                let via_call = calls[index].iter().any(|name| {
                    !atomic(name)
                        && self
                            .by_name
                            .get(name)
                            .is_some_and(|targets| targets.iter().any(|&target| reaches[target]))
                });
                let via_nested = nested_of[index].iter().any(|&target| reaches[target]);
                if !reaches[index] && (via_call || via_nested) {
                    reaches[index] = true;
                    changed = true;
                }
                let relevant_call = calls[index].iter().any(|name| {
                    !atomic(name)
                        && self
                            .by_name
                            .get(name)
                            .is_some_and(|targets| targets.iter().any(|&target| relevant[target]))
                });
                if !relevant[index] && (relevant_call || reaches[index]) {
                    relevant[index] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        // The operation, or a function reaching it, used as a value (not called, not exported, not
        // a declaration): a computed call may then reach it
        let reaching = self
            .functions
            .iter()
            .enumerate()
            .filter(|(index, function)| reaches[*index] && !function.name.is_empty())
            .map(|(_, function)| function.name.clone())
            .chain([self.spec.op.clone()])
            .collect::<BTreeSet<_>>();
        let mut value_ref = false;
        for file in 0..self.sources.len() {
            let tokens = &self.sources[file].tokens;
            let mut export_until = 0;
            for index in 0..tokens.len() {
                let text = tokens[index].text.as_str();
                if (text == "module"
                    && tokens.get(index + 1).is_some_and(|token| token.text == "."))
                    || text == "exports"
                    || text == "export"
                    || (matches!(text, "const" | "let" | "var")
                        && tokens.get(index + 1).is_some_and(|token| token.text == "{"))
                {
                    export_until = statement_end(tokens, &self.sources[file].partner, index);
                }
                if index < export_until
                    || tokens[index].kind != Kind::Ident
                    || !reaching.contains(&self.resolve(file, text))
                {
                    continue;
                }
                let next = tokens
                    .get(index + 1)
                    .map_or("", |token| token.text.as_str());
                let previous = index
                    .checked_sub(1)
                    .map_or("", |at| tokens[at].text.as_str());
                if next == "("
                    || previous == "function"
                    || previous == "."
                    || self.starts[file].contains_key(&index)
                    || next == "="
                        && matches!(
                            tokens.get(index.wrapping_sub(1)).map(|t| t.text.as_str()),
                            Some("const" | "let" | "var")
                        )
                {
                    continue;
                }
                value_ref = true;
            }
        }
        // A function with a computed call may reach the operation when it is used as a value
        if value_ref {
            for index in 0..count {
                if dynamic[index] && !reaches[index] {
                    reaches[index] = true;
                    relevant[index] = true;
                }
            }
            loop {
                let mut changed = false;
                for index in 0..count {
                    if !reaches[index]
                        && !atomic(&self.functions[index].name)
                        && calls[index].iter().any(|name| {
                            !atomic(name)
                                && self.by_name.get(name).is_some_and(|targets| {
                                    targets.iter().any(|&target| reaches[target])
                                })
                        })
                    {
                        reaches[index] = true;
                        relevant[index] = true;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
        }
        self.reaches = reaches;
        self.relevant = relevant;
        self.value_ref = value_ref;
    }

    /** Find writes to preserved fields (member assignments, Object.assign or spread with the field)
     * Input
        - None (uses self)
     * Output
        - None (adds to self.out.writes)
    */
    fn preserved_writes(&mut self) {
        let mut writes = Vec::new();
        for source in &self.sources {
            let tokens = &source.tokens;
            for field in &self.spec.preserve {
                for index in 1..tokens.len() {
                    if tokens[index].text != *field || tokens[index].kind != Kind::Ident {
                        continue;
                    }
                    let previous = tokens[index - 1].text.as_str();
                    let next = tokens
                        .get(index + 1)
                        .map_or("", |token| token.text.as_str());
                    let member_write = matches!(previous, "." | "?.")
                        && matches!(
                            next,
                            "=" | "+=" | "-=" | "*=" | "/=" | "??=" | "||=" | "&&=" | "++" | "--"
                        );
                    // { ...ticket, field: value } or Object.assign(x, { field: value })
                    let literal_write = next == ":" && {
                        let open = (0..index).rev().find(|&at| {
                            tokens[at].text == "{"
                                && source.partner[at].is_some_and(|close| close > index)
                        });
                        open.is_some_and(|open| {
                            let close = source.partner[open].unwrap_or(open);
                            let spread = (open..close).any(|at| tokens[at].text == "...");
                            let assign = open >= 4
                                && tokens[open - 1].text != "="
                                && (open.saturating_sub(6)..open)
                                    .any(|at| tokens[at].text == "assign");
                            let destructuring = (close + 1 < tokens.len()
                                && tokens[close + 1].text == "=")
                                || (open > 0
                                    && matches!(
                                        tokens[open - 1].text.as_str(),
                                        "const" | "let" | "var"
                                    ));
                            !destructuring && (spread || assign)
                        })
                    };
                    if member_write || literal_write {
                        writes.push(Write {
                            field: field.clone(),
                            step: Step {
                                file: source.path.clone(),
                                line: tokens[index].line,
                                symbol: String::new(),
                                note: format!("writes {field}"),
                            },
                        });
                    }
                }
            }
        }
        self.out.writes = writes;
    }

    /** Normalized text of a token range with the path's bindings substituted
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens
        - env: &HashMap<String, Bind> - bindings
     * Output
        - String
    */
    fn text(&self, file: usize, range: (usize, usize), env: &HashMap<String, Bind>) -> String {
        let tokens = &self.sources[file].tokens;
        let mut parts = Vec::new();
        let mut index = range.0;
        while index < range.1 {
            if let Some(&function) = self.starts[file].get(&index) {
                parts.push("<function>".to_string());
                index = self.functions[function].body.1 + 1;
                continue;
            }
            let token = &tokens[index];
            let previous = index.checked_sub(1).map(|at| tokens[at].text.as_str());
            let member = matches!(previous, Some("." | "?."));
            match (token.kind, env.get(&token.text)) {
                (Kind::Ident, Some(bind)) if !member => parts.push(match bind {
                    Bind::Expr(text) => text.clone(),
                    Bind::Call(name, args) => format!("{name}({})", args.join(", ")),
                    Bind::Bool(value) => value.to_string(),
                    Bind::Func(name) => name.clone(),
                    Bind::Opaque(text) => text.clone(),
                }),
                _ => parts.push(token.text.clone()),
            }
            index += 1;
        }
        compact(&parts)
    }

    /** The arguments of a call, normalized
     * Input
        - file: usize - source
        - site: &Site - call
        - env: &HashMap<String, Bind> - bindings
     * Output
        - Vec<String>
    */
    fn args(&self, file: usize, site: &Site, env: &HashMap<String, Bind>) -> Vec<String> {
        split_commas(&self.sources[file], (site.open + 1, site.close))
            .into_iter()
            .map(|range| self.text(file, range, env))
            .collect()
    }

    /** A step of the path
     * Input
        - file: usize - source
        - line: usize - line
        - note: String - what happens
     * Output
        - Step
    */
    fn step(&self, file: usize, line: usize, note: String) -> Step {
        let symbol = self.stack.last().map_or_else(String::new, |&index| {
            let function = &self.functions[index];
            if function.name.is_empty() {
                self.root.0.clone()
            } else {
                function.name.clone()
            }
        });
        Step {
            file: self.sources[file].path.clone(),
            line,
            symbol,
            note,
        }
    }

    /** Record a coverage gap
     * Input
        - code: &str - reason code
        - message: String - what is unknown
        - evidence: &str - what would settle it
        - path: Vec<Step> - how the analysis got there
     * Output
        - None
    */
    fn gap(&mut self, code: &str, message: String, evidence: &str, path: Vec<Step>) {
        self.out.gaps.push(Gap {
            code: code.into(),
            message,
            evidence: evidence.into(),
            path,
        });
    }

    /** Analyze one function from a state (the caller set the bindings)
     * Input
        - index: usize - function
        - state: St - entry state
     * Output
        - Flow
    */
    fn run_function(&mut self, index: usize, state: St) -> Flow {
        let function = &self.functions[index];
        let file = function.file;
        if function.expression {
            let body = function.body;
            let line = self.sources[file]
                .tokens
                .get(body.0)
                .map_or(function.line, |token| token.line);
            return self.exec(file, &[Stmt::Return(Some(body), line)], vec![state]);
        }
        let statements = match self.bodies.get(&index) {
            Some(statements) => statements.clone(),
            None => {
                let parsed = self.block(file, function.body);
                self.bodies.insert(index, parsed.clone());
                parsed
            }
        };
        self.exec(file, &statements, vec![state])
    }

    /** Parse the statements of a token range
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens
     * Output
        - Vec<Stmt>
    */
    fn block(&self, file: usize, range: (usize, usize)) -> Vec<Stmt> {
        let mut statements = Vec::new();
        let mut index = range.0;
        while index < range.1 {
            let (statement, next) = self.statement(file, index, range.1);
            if let Some(statement) = statement {
                statements.push(statement);
            }
            index = next.max(index + 1);
        }
        statements
    }

    /** Parse one statement
     * Input
        - file: usize - source
        - index: usize - its first token
        - end: usize - end of the enclosing block
     * Output
        - (Option<Stmt>, usize) the statement and the token after it
    */
    fn statement(&self, file: usize, index: usize, end: usize) -> (Option<Stmt>, usize) {
        let source = &self.sources[file];
        let tokens = &source.tokens;
        let partner = &source.partner;
        let text = |at: usize| {
            if at < end {
                tokens[at].text.as_str()
            } else {
                ""
            }
        };
        let close = |at: usize| partner[at].unwrap_or(at).min(end);
        let after = |at: usize| if text(at) == ";" { at + 1 } else { at };
        let line = tokens[index].line;
        if let Some(&function) = self.starts[file].get(&index) {
            return (None, self.functions[function].body.1 + 1);
        }
        match text(index) {
            ";" => (None, index + 1),
            "{" => {
                let end_brace = close(index);
                (
                    Some(Stmt::Block(self.block(file, (index + 1, end_brace)))),
                    end_brace + 1,
                )
            }
            "if" if text(index + 1) == "(" => {
                let condition_end = close(index + 1);
                let (then, next) = self.branch(file, condition_end + 1, end);
                let (otherwise, next) = if text(next) == "else" {
                    self.branch(file, next + 1, end)
                } else {
                    (Vec::new(), next)
                };
                (
                    Some(Stmt::If((index + 2, condition_end), then, otherwise)),
                    next,
                )
            }
            "return" => {
                let stop = expression_end(tokens, partner, index + 1, end);
                let value = (stop > index + 1).then_some((index + 1, stop));
                (Some(Stmt::Return(value, line)), after(stop))
            }
            "throw" => {
                let stop = expression_end(tokens, partner, index + 1, end);
                (Some(Stmt::Throw((index + 1, stop), line)), after(stop))
            }
            "const" | "let" | "var" => {
                let stop = expression_end(tokens, partner, index + 1, end);
                (Some(self.declaration(file, index + 1, stop)), after(stop))
            }
            "for" | "while" if text(index + 1) == "(" => {
                let header_end = close(index + 1);
                let (_, next) = self.branch(file, header_end + 1, end);
                (Some(Stmt::Opaque("loop", (index, next), line)), next)
            }
            "do" => {
                let (_, next) = self.branch(file, index + 1, end);
                let next = if text(next) == "while" && text(next + 1) == "(" {
                    after(close(next + 1) + 1)
                } else {
                    next
                };
                (Some(Stmt::Opaque("loop", (index, next), line)), next)
            }
            "switch" if text(index + 1) == "(" => {
                let header_end = close(index + 1);
                let body_end = if text(header_end + 1) == "{" {
                    close(header_end + 1)
                } else {
                    header_end
                };
                (
                    Some(Stmt::Opaque("switch", (index, body_end + 1), line)),
                    body_end + 1,
                )
            }
            "try" if text(index + 1) == "{" => {
                let body_end = close(index + 1);
                let body = self.block(file, (index + 2, body_end));
                let mut next = body_end + 1;
                let mut catch = None;
                let mut finally = None;
                if text(next) == "catch" {
                    next += 1;
                    if text(next) == "(" {
                        next = close(next) + 1;
                    }
                    if text(next) == "{" {
                        let catch_end = close(next);
                        catch = Some(self.block(file, (next + 1, catch_end)));
                        next = catch_end + 1;
                    }
                }
                if text(next) == "finally" && text(next + 1) == "{" {
                    let finally_end = close(next + 1);
                    finally = Some((next + 2, finally_end));
                    next = finally_end + 1;
                }
                (Some(Stmt::Try(body, catch, finally, line)), next)
            }
            "class" => {
                let open = (index..end).find(|&at| text(at) == "{");
                (None, open.map_or(end, |open| close(open) + 1))
            }
            "else" | "async" | "export" | "default" => (None, index + 1),
            _ => {
                let stop = expression_end(tokens, partner, index, end);
                // NAME = EXPR or a.b.c = EXPR (not ==, ===, =>)
                let assign =
                    (index..stop).find(|&at| tokens[at].text == "=" && partner[at].is_none());
                let statement = match assign {
                    Some(at)
                        if (index..at).all(|i| {
                            tokens[i].kind == Kind::Ident
                                || matches!(tokens[i].text.as_str(), "." | "?.")
                        }) && at > index =>
                    {
                        let target = compact(
                            &(index..at)
                                .map(|i| tokens[i].text.clone())
                                .collect::<Vec<_>>(),
                        );
                        Stmt::Assign(target, (at + 1, stop))
                    }
                    _ => Stmt::Expr(index, stop),
                };
                (Some(statement), after(stop))
            }
        }
    }

    /** Parse the branch of an if, else, or loop: a block or one statement
     * Input
        - file: usize - source
        - index: usize - first token
        - end: usize - end of the enclosing block
     * Output
        - (Vec<Stmt>, usize) its statements and the token after it
    */
    fn branch(&self, file: usize, index: usize, end: usize) -> (Vec<Stmt>, usize) {
        let tokens = &self.sources[file].tokens;
        if index < end && tokens[index].text == "{" {
            let close = self.sources[file].partner[index].unwrap_or(end).min(end);
            (self.block(file, (index + 1, close)), close + 1)
        } else if index < end {
            let (statement, next) = self.statement(file, index, end);
            (statement.into_iter().collect(), next)
        } else {
            (Vec::new(), index)
        }
    }

    /** Parse a declaration's first declarator (the later ones are opaque)
     * Input
        - file: usize - source
        - start: usize - token after const/let/var
        - stop: usize - end of the statement
     * Output
        - Stmt
    */
    fn declaration(&self, file: usize, start: usize, stop: usize) -> Stmt {
        let tokens = &self.sources[file].tokens;
        if start >= stop {
            return Stmt::Expr(start, stop);
        }
        if tokens[start].kind != Kind::Ident {
            // A pattern: its names are opaque, its initializer still runs
            let equals = (start..stop)
                .find(|&at| tokens[at].text == "=" && self.sources[file].partner[at].is_none());
            return Stmt::Decl("{}".into(), equals.map(|at| (at + 1, stop)));
        }
        let name = tokens[start].text.clone();
        let mut at = start + 1;
        while at < stop && tokens[at].text != "=" && tokens[at].text != "," {
            at += 1;
        }
        if at < stop && tokens[at].text == "=" {
            let value_end = split_commas(&self.sources[file], (at + 1, stop))
                .first()
                .map_or(stop, |range| range.1);
            Stmt::Decl(name, Some((at + 1, value_end)))
        } else {
            Stmt::Decl(name, None)
        }
    }

    /** Execute statements on a set of states
     * Input
        - file: usize - source
        - statements: &[Stmt] - statements
        - states: Vec<St> - entry states
     * Output
        - Flow
    */
    fn exec(&mut self, file: usize, statements: &[Stmt], states: Vec<St>) -> Flow {
        let mut flow = Flow {
            fall: states,
            ..Flow::default()
        };
        for statement in statements {
            if flow.fall.is_empty() {
                break;
            }
            self.work += flow.fall.len();
            if self.work > MAX_WORK {
                let path = flow.fall[0].path.clone();
                self.gap(
                    "PATH_LIMIT",
                    "the analysis stopped at its work limit".into(),
                    "split the flow or narrow the contract's scope",
                    path,
                );
                flow.fall.clear();
                break;
            }
            let states = std::mem::take(&mut flow.fall);
            let step = self.statement_flow(file, statement, states);
            flow.fall = self.bounded(step.fall);
            flow.ret.extend(step.ret);
            flow.throw.extend(step.throw);
        }
        flow
    }

    /** Keep at most MAX_STATES states, reporting a gap when more were dropped
     * Input
        - states: Vec<St> - states
     * Output
        - Vec<St>
    */
    fn bounded(&mut self, mut states: Vec<St>) -> Vec<St> {
        if states.len() > MAX_STATES {
            let path = states[MAX_STATES].path.clone();
            states.truncate(MAX_STATES);
            if self.reaches.iter().any(|reach| *reach) {
                self.gap(
                    "PATH_LIMIT",
                    format!(
                        "more than {MAX_STATES} paths meet at one point; the rest were not modeled"
                    ),
                    "simplify the branches before the protected operation",
                    path,
                );
            }
        }
        states
    }

    /** Execute one statement
     * Input
        - file: usize - source
        - statement: &Stmt - statement
        - states: Vec<St> - entry states
     * Output
        - Flow
    */
    fn statement_flow(&mut self, file: usize, statement: &Stmt, states: Vec<St>) -> Flow {
        let mut flow = Flow::default();
        match statement {
            Stmt::Expr(start, stop) => {
                for state in states {
                    let (fall, throw) = self.expression(file, (*start, *stop), state);
                    flow.fall.extend(fall);
                    flow.throw.extend(throw);
                }
            }
            Stmt::Decl(name, value) => {
                for state in states {
                    match value {
                        None => {
                            let mut state = state;
                            state
                                .env
                                .insert(name.clone(), Bind::Opaque(format!("?{name}")));
                            flow.fall.push(state);
                        }
                        Some(range) => {
                            let (bound, throw) = self.value(file, *range, state);
                            flow.throw.extend(throw);
                            for (mut state, bind) in bound {
                                if name != "{}" {
                                    state.env.insert(name.clone(), bind);
                                }
                                flow.fall.push(state);
                            }
                        }
                    }
                }
            }
            Stmt::Assign(target, range) => {
                for state in states {
                    let (bound, throw) = self.value(file, *range, state);
                    flow.throw.extend(throw);
                    for (mut state, bind) in bound {
                        if !target.contains('.') {
                            state.env.insert(target.clone(), bind);
                        }
                        flow.fall.push(state);
                    }
                }
            }
            Stmt::If(condition, then, otherwise) => {
                for state in states {
                    let (yes, no, throw) = self.condition(file, *condition, state);
                    flow.throw.extend(throw);
                    let then_flow = self.exec(file, then, yes);
                    let else_flow = self.exec(file, otherwise, no);
                    for part in [then_flow, else_flow] {
                        flow.fall.extend(part.fall);
                        flow.ret.extend(part.ret);
                        flow.throw.extend(part.throw);
                    }
                }
            }
            Stmt::Return(value, line) => {
                for state in states {
                    match value {
                        None => flow.ret.push((state, Ret::Other)),
                        Some(range) => {
                            let (bound, throw) = self.value(file, *range, state);
                            flow.throw.extend(throw);
                            for (mut state, bind) in bound {
                                let ret = match bind {
                                    Bind::Call(name, args) => Ret::Call(name, args),
                                    Bind::Bool(value) => Ret::Bool(value),
                                    _ => Ret::Other,
                                };
                                let note =
                                    format!("returns {}", self.text(file, *range, &state.env));
                                state.path.push(self.step(file, *line, note));
                                flow.ret.push((state, ret));
                            }
                        }
                    }
                }
            }
            Stmt::Throw(range, line) => {
                for state in states {
                    let (fall, throw) = self.expression(file, *range, state);
                    flow.throw.extend(throw);
                    for mut state in fall {
                        state.path.push(self.step(file, *line, "throws".into()));
                        flow.throw.push(state);
                    }
                }
            }
            Stmt::Block(statements) => return self.exec(file, statements, states),
            Stmt::Try(body, catch, finally, line) => {
                let entry = states.clone();
                let body_flow = self.exec(file, body, states);
                flow.fall.extend(body_flow.fall);
                flow.ret.extend(body_flow.ret);
                match catch {
                    Some(catch) => {
                        // Any call in the try block may throw: the catch block starts from the facts
                        // that held when the try block was entered
                        let starts = entry
                            .into_iter()
                            .map(|mut state| {
                                state.path.push(self.step(
                                    file,
                                    *line,
                                    "an exception leaves the try block".into(),
                                ));
                                state
                            })
                            .collect();
                        let catch_flow = self.exec(file, catch, starts);
                        flow.fall.extend(catch_flow.fall);
                        flow.ret.extend(catch_flow.ret);
                        flow.throw.extend(catch_flow.throw);
                    }
                    None => flow.throw.extend(body_flow.throw),
                }
                if let Some(range) = finally {
                    if self.range_reaches(file, *range) {
                        let path = flow
                            .fall
                            .first()
                            .map(|state| state.path.clone())
                            .unwrap_or_default();
                        self.gap(
                            "FINALLY_REACHES_OPERATION",
                            "a finally block reaches the protected operation".into(),
                            "move the operation out of the finally block",
                            path,
                        );
                    }
                }
            }
            Stmt::Opaque(kind, range, line) => {
                let reaches = self.range_reaches(file, *range);
                for mut state in states {
                    if reaches {
                        let mut path = state.path.clone();
                        path.push(self.step(
                            file,
                            *line,
                            format!("a {kind} that may reach the operation"),
                        ));
                        let code = if *kind == "loop" {
                            "LOOP_REACHES_OPERATION"
                        } else {
                            "SWITCH_REACHES_OPERATION"
                        };
                        self.gap(code, format!("a {kind} at {}:{line} may reach {}; iterations and cases are not modeled", self.sources[file].path, self.spec.op), "a trace of the authorized test run covering this path, or a rewrite without the loop", path);
                    }
                    // Whatever the loop assigns is unknown afterwards
                    let tokens = &self.sources[file].tokens;
                    for at in range.0..range.1.min(tokens.len()) {
                        if tokens[at].kind == Kind::Ident
                            && tokens.get(at + 1).is_some_and(|token| token.text == "=")
                        {
                            let name = tokens[at].text.clone();
                            state
                                .env
                                .insert(name.clone(), Bind::Opaque(format!("?{name}")));
                        }
                    }
                    flow.fall.push(state);
                }
            }
        }
        flow
    }

    /** Report whether a token range may reach the operation
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens
     * Output
        - bool
    */
    fn range_reaches(&self, file: usize, range: (usize, usize)) -> bool {
        let (sites, nested) = self.sites(file, range);
        sites.iter().any(|site| {
            site.name == self.spec.op
                || (site.dynamic && self.value_ref)
                || self
                    .by_name
                    .get(&site.name)
                    .is_some_and(|targets| targets.iter().any(|&target| self.reaches[target]))
        }) || nested.iter().any(|&function| self.reaches[function])
    }

    /** Evaluate an expression's calls in order
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens
        - state: St - state
     * Output
        - (Vec<St>, Vec<St>) states after it, and states that threw
    */
    fn expression(&mut self, file: usize, range: (usize, usize), state: St) -> (Vec<St>, Vec<St>) {
        let (sites, nested) = self.sites(file, range);
        for function in nested {
            if self.reaches[function] {
                let line = self.functions[function].line;
                let mut path = state.path.clone();
                path.push(self.step(
                    file,
                    line,
                    "passes a callback that may reach the operation".into(),
                ));
                self.gap("CALLBACK_REACHES_OPERATION", format!("a callback at {}:{line} may reach {} when something outside the model calls it", self.sources[file].path, self.spec.op), "a trace of the authorized test run, or calling the guarded function directly", path);
            }
        }
        let mut states = vec![state];
        let mut thrown = Vec::new();
        for site in sites {
            let mut next = Vec::new();
            for state in states {
                let (fall, _, throw) = self.call(file, &site, state);
                next.extend(fall);
                thrown.extend(throw);
            }
            states = self.bounded(next);
        }
        (states, thrown)
    }

    /** Evaluate one call
     * Input
        - file: usize - source
        - site: &Site - call
        - state: St - state
     * Output
        - (Vec<St>, Vec<(St, Ret)>, Vec<St>) states after it, the same with the value it returned,
          and states that threw
    */
    fn call(
        &mut self,
        file: usize,
        site: &Site,
        mut state: St,
    ) -> (Vec<St>, Vec<(St, Ret)>, Vec<St>) {
        let name = match state.env.get(&site.name) {
            Some(Bind::Func(target)) => target.clone(),
            _ => site.name.clone(),
        };
        let args = self.args(file, site, &state.env);
        let written = self.args(file, site, &HashMap::new()).join(", ");
        if site.dynamic
            || matches!(
                state.env.get(&site.name),
                Some(Bind::Opaque(_) | Bind::Expr(_))
            ) && !self.by_name.contains_key(&name)
                && name != self.spec.op
        {
            if site.dynamic && self.value_ref {
                let mut path = state.path.clone();
                path.push(self.step(file, site.line, "a computed call".into()));
                self.gap("DYNAMIC_DISPATCH", format!("a computed call at {}:{} may reach {} (it is stored as a value in scope)", self.sources[file].path, site.line, self.spec.op), "a trace of the authorized test run covering every target of the lookup, or a direct call to the guarded function", path);
            }
            return (vec![state.clone()], vec![(state, Ret::Other)], Vec::new());
        }
        if name == self.spec.op {
            let mut path = state.path.clone();
            path.push(self.step(file, site.line, format!("calls {name}({written})")));
            self.out.arrivals.push(Arrival {
                root: self.root.0.clone(),
                root_file: self.root.1.clone(),
                args,
                facts: state.facts.clone(),
                path,
            });
            return (vec![state.clone()], vec![(state, Ret::Other)], Vec::new());
        }
        if self.spec.checks.contains(&name) {
            return (
                vec![state.clone()],
                vec![(state, Ret::Call(name, args))],
                Vec::new(),
            );
        }
        if self.spec.invalidators.contains(&name) {
            let before = state.facts.len();
            state
                .facts
                .retain(|fact| !fact.args.iter().any(|arg| args.contains(arg)));
            if state.facts.len() != before {
                let note = format!(
                    "calls {name}({}), which invalidates earlier checks on it",
                    args.join(", ")
                );
                state.path.push(self.step(file, site.line, note));
            }
            return (vec![state.clone()], vec![(state, Ret::Other)], Vec::new());
        }
        let Some(targets) = self.by_name.get(&name).cloned() else {
            return (vec![state.clone()], vec![(state, Ret::Other)], Vec::new());
        };
        let relevant = targets.iter().any(|&target| self.relevant[target]);
        if !relevant {
            return (vec![state.clone()], vec![(state, Ret::Other)], Vec::new());
        }
        if targets.len() > 1 && targets.iter().any(|&target| self.reaches[target]) {
            let mut path = state.path.clone();
            path.push(self.step(
                file,
                site.line,
                format!("calls {name}, defined more than once"),
            ));
            self.gap("AMBIGUOUS_CALL", format!("{name} is defined {} times in scope; which one runs at {}:{} is not known statically", targets.len(), self.sources[file].path, site.line), "a trace of the authorized test run, or one definition per name in scope", path);
            return (vec![state.clone()], vec![(state, Ret::Other)], Vec::new());
        }
        let target = targets[0];
        if self.stack.contains(&target) || self.stack.len() >= MAX_DEPTH {
            if self.reaches[target] {
                let mut path = state.path.clone();
                path.push(self.step(file, site.line, format!("calls {name} again")));
                let code = if self.stack.contains(&target) {
                    "RECURSION_REACHES_OPERATION"
                } else {
                    "DEPTH_LIMIT"
                };
                self.gap(
                    code,
                    format!(
                        "{name} at {}:{} is recursive or too deep to follow",
                        self.sources[file].path, site.line
                    ),
                    "a trace of the authorized test run covering this path",
                    path,
                );
            }
            return (vec![state.clone()], vec![(state, Ret::Other)], Vec::new());
        }
        // Inline: bind the parameters to the arguments in the caller's terms
        let caller_env = state.env.clone();
        let mut env = HashMap::new();
        for (index, param) in self.functions[target].params.iter().enumerate() {
            let value = args
                .get(index)
                .cloned()
                .unwrap_or_else(|| "undefined".into());
            env.insert(param.clone(), Bind::Expr(value));
        }
        state.env = env;
        state
            .path
            .push(self.step(file, site.line, format!("calls {name}({written})")));
        self.stack.push(target);
        let flow = self.run_function(target, state);
        self.stack.pop();
        let restore = |mut state: St| {
            state.env = caller_env.clone();
            state
        };
        let mut fall = Vec::new();
        let mut valued = Vec::new();
        for state in flow.fall {
            let state = restore(state);
            fall.push(state.clone());
            valued.push((state, Ret::Other));
        }
        for (state, ret) in flow.ret {
            let state = restore(state);
            fall.push(state.clone());
            valued.push((state, ret));
        }
        let throw = flow.throw.into_iter().map(restore).collect();
        (fall, valued, throw)
    }

    /** Evaluate a value (an initializer, an assignment, a return) to what it binds
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens
        - state: St - state
     * Output
        - (Vec<(St, Bind)>, Vec<St>) states with the value, and states that threw
    */
    fn value(
        &mut self,
        file: usize,
        range: (usize, usize),
        state: St,
    ) -> (Vec<(St, Bind)>, Vec<St>) {
        let tokens = &self.sources[file].tokens;
        let mut start = range.0;
        while start < range.1 && tokens[start].text == "await" {
            start += 1;
        }
        let range = (start, range.1);
        if range.1 == range.0 + 1 {
            let token = &tokens[range.0];
            if token.text == "true" || token.text == "false" {
                return (vec![(state, Bind::Bool(token.text == "true"))], Vec::new());
            }
            if token.kind == Kind::Ident {
                let name = self.resolve(file, &token.text);
                if let Some(bind) = state.env.get(&name).cloned() {
                    return (vec![(state, bind)], Vec::new());
                }
                if self.by_name.contains_key(&name) || name == self.spec.op {
                    return (vec![(state, Bind::Func(name))], Vec::new());
                }
            }
        }
        if let Some(&function) = self.starts[file].get(&range.0) {
            let name = self.functions[function].name.clone();
            return (vec![(state, Bind::Func(name))], Vec::new());
        }
        // A single call: its value is what the call returns
        if let Some(site) = self.single_call(file, range) {
            let (sites, _) = self.sites(file, (site.open + 1, site.close));
            let mut states = vec![state];
            let mut thrown = Vec::new();
            for inner in sites {
                let mut next = Vec::new();
                for state in states {
                    let (fall, _, throw) = self.call(file, &inner, state);
                    next.extend(fall);
                    thrown.extend(throw);
                }
                states = next;
            }
            let mut out = Vec::new();
            for state in states {
                let (_, valued, throw) = self.call(file, &site, state);
                thrown.extend(throw);
                for (state, ret) in valued {
                    let bind = match ret {
                        Ret::Call(name, args) => Bind::Call(name, args),
                        Ret::Bool(value) => Bind::Bool(value),
                        Ret::Other => Bind::Expr(self.text(file, range, &state.env)),
                    };
                    out.push((state, bind));
                }
            }
            return (out, thrown);
        }
        let text = self.text(file, range, &state.env);
        let (fall, throw) = self.expression(file, range, state);
        (
            fall.into_iter()
                .map(|state| (state, Bind::Expr(text.clone())))
                .collect(),
            throw,
        )
    }

    /** The call a whole range is, if it is exactly one call (a.b.c(...))
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens
     * Output
        - Option<Site>
    */
    fn single_call(&self, file: usize, range: (usize, usize)) -> Option<Site> {
        let tokens = &self.sources[file].tokens;
        if range.1 < range.0 + 3 || tokens[range.1 - 1].text != ")" {
            return None;
        }
        let open = self.sources[file].partner[range.1 - 1]?;
        let name_at = open.checked_sub(1)?;
        if name_at < range.0
            || tokens[name_at].kind != Kind::Ident
            || NOT_CALLS.contains(&tokens[name_at].text.as_str())
        {
            return None;
        }
        // Everything before the name is a member chain
        let chain = (range.0..name_at).all(|at| {
            tokens[at].kind == Kind::Ident || matches!(tokens[at].text.as_str(), "." | "?.")
        });
        if !chain {
            return None;
        }
        Some(Site {
            name: self.resolve(file, &tokens[name_at].text),
            open,
            close: range.1 - 1,
            line: tokens[name_at].line,
            dynamic: false,
        })
    }

    /** Split a condition into the states where it is true and where it is false
     * Input
        - file: usize - source
        - range: (usize, usize) - tokens of the condition
        - state: St - state
     * Output
        - (Vec<St>, Vec<St>, Vec<St>) true states, false states, and states that threw
    */
    fn condition(
        &mut self,
        file: usize,
        range: (usize, usize),
        state: St,
    ) -> (Vec<St>, Vec<St>, Vec<St>) {
        let (start, end) = trim_parens(&self.sources[file], range);
        let tokens = &self.sources[file].tokens;
        if start >= end {
            return (vec![state.clone()], vec![state], Vec::new());
        }
        for operator in ["||", "&&"] {
            let parts = split_top(&self.sources[file], (start, end), operator);
            if parts.len() > 1 {
                let mut pending = vec![state];
                let mut decided = Vec::new();
                let mut thrown = Vec::new();
                for part in parts {
                    let mut next = Vec::new();
                    for state in pending {
                        let (yes, no, throw) = self.condition(file, part, state);
                        thrown.extend(throw);
                        if operator == "||" {
                            decided.extend(yes);
                            next.extend(no);
                        } else {
                            decided.extend(no);
                            next.extend(yes);
                        }
                    }
                    pending = self.bounded(next);
                }
                return if operator == "||" {
                    (decided, pending, thrown)
                } else {
                    (pending, decided, thrown)
                };
            }
        }
        if tokens[start].text == "!" {
            let (yes, no, throw) = self.condition(file, (start + 1, end), state);
            return (no, yes, throw);
        }
        if tokens[start].text == "await" {
            return self.condition(file, (start + 1, end), state);
        }
        // X === true, X == false, X !== true
        if end >= start + 3
            && matches!(tokens[end - 1].text.as_str(), "true" | "false")
            && matches!(tokens[end - 2].text.as_str(), "===" | "==" | "!==" | "!=")
        {
            let negated = (tokens[end - 1].text == "false")
                ^ matches!(tokens[end - 2].text.as_str(), "!==" | "!=");
            let (yes, no, throw) = self.condition(file, (start, end - 2), state);
            return if negated {
                (no, yes, throw)
            } else {
                (yes, no, throw)
            };
        }
        let line = tokens[start].line;
        let single = (end == start + 1 && tokens[start].kind == Kind::Ident)
            .then(|| tokens[start].text.clone());
        let (bound, thrown) = if let Some(name) = single {
            (
                vec![(
                    state.clone(),
                    state
                        .env
                        .get(&name)
                        .cloned()
                        .unwrap_or(Bind::Opaque(String::new())),
                )],
                Vec::new(),
            )
        } else if self.single_call(file, (start, end)).is_some() {
            self.value(file, (start, end), state)
        } else {
            let (fall, throw) = self.expression(file, (start, end), state);
            (
                fall.into_iter()
                    .map(|state| (state, Bind::Opaque(String::new())))
                    .collect(),
                throw,
            )
        };
        let shown = self.text(file, (start, end), &HashMap::new());
        let mut yes = Vec::new();
        let mut no = Vec::new();
        for (state, bind) in bound {
            match bind {
                Bind::Call(name, args) => {
                    for (value, list) in [(true, &mut yes), (false, &mut no)] {
                        let mut state = state.clone();
                        state.facts.push(Fact {
                            name: name.clone(),
                            args: args.clone(),
                            value,
                            file: self.sources[file].path.clone(),
                            line,
                        });
                        state.path.push(self.step(
                            file,
                            line,
                            format!("{name}({}) returned {value}", args.join(", ")),
                        ));
                        list.push(state);
                    }
                }
                Bind::Bool(true) => yes.push(state),
                Bind::Bool(false) => no.push(state),
                _ => {
                    for (value, list) in [(true, &mut yes), (false, &mut no)] {
                        let mut state = state.clone();
                        state
                            .path
                            .push(self.step(file, line, format!("({shown}) is {value}")));
                        list.push(state);
                    }
                }
            }
        }
        (yes, no, thrown)
    }
}

/** The name a function expression is assigned to (const f = ..., f: ..., this.f = ...)
 * Input
    - tokens: &[Token] - tokens
    - start: usize - first token of the function expression
 * Output
    - String ("" when anonymous)
*/
fn assigned_name(tokens: &[Token], start: usize) -> String {
    if start >= 2
        && (tokens[start - 1].text == "=" || tokens[start - 1].text == ":")
        && tokens[start - 2].kind == Kind::Ident
    {
        // A ':' inside a parameter list is a type, not a property
        return tokens[start - 2].text.clone();
    }
    String::new()
}

/** The parameter names of a parameter list
 * Input
    - tokens: &[Token] - tokens
    - open: usize - its '('
    - close: usize - its ')'
 * Output
    - Vec<String>
*/
fn params(tokens: &[Token], open: usize, close: usize) -> Vec<String> {
    let mut names = Vec::new();
    let mut depth = 0;
    let mut expecting = true;
    for token in &tokens[open + 1..close] {
        match token.text.as_str() {
            "(" | "[" | "{" | "<" => {
                if depth == 0 && expecting {
                    names.push("{}".into());
                    expecting = false;
                }
                depth += 1;
            }
            ")" | "]" | "}" | ">" => depth -= 1,
            "," if depth == 0 => expecting = true,
            "..." => {}
            _ if depth == 0 && expecting && token.kind == Kind::Ident => {
                names.push(token.text.clone());
                expecting = false;
            }
            _ => {}
        }
    }
    names
}

/** Where an expression starting at a token ends: a ';', a closing bracket of the enclosing level, a
 * top-level ',' (for an arrow body), or a statement word on a new line
 * Input
    - tokens: &[Token] - tokens
    - partner: &[Option<usize>] - matching brackets
    - start: usize - first token
    - end: usize - limit
 * Output
    - usize the token after the expression
*/
fn expression_end(tokens: &[Token], partner: &[Option<usize>], start: usize, end: usize) -> usize {
    let mut index = start;
    let end = end.min(tokens.len());
    while index < end {
        let token = &tokens[index];
        match token.text.as_str() {
            ";" => return index,
            "(" | "[" | "{" if token.kind == Kind::Punct => {
                index = partner[index].map_or(index + 1, |close| close + 1);
                continue;
            }
            ")" | "]" | "}" if token.kind == Kind::Punct => return index,
            "," if token.kind == Kind::Punct => {
                // A comma inside a declaration list or an arrow body passed as an argument ends it
                if start > 0 && tokens[start - 1].text == "=>" {
                    return index;
                }
            }
            word if index > start
                && STATEMENT_WORDS.contains(&word)
                && token.line > tokens[index - 1].line =>
            {
                return index;
            }
            _ => {}
        }
        index += 1;
    }
    end
}

/** The end of the statement starting at a token (for skipping exports)
 * Input
    - tokens: &[Token] - tokens
    - partner: &[Option<usize>] - matching brackets
    - start: usize - first token
 * Output
    - usize
*/
fn statement_end(tokens: &[Token], partner: &[Option<usize>], start: usize) -> usize {
    expression_end(tokens, partner, start + 1, tokens.len())
}

/** Split a range at its top-level commas
 * Input
    - source: &Source - file
    - range: (usize, usize) - tokens
 * Output
    - Vec<(usize, usize)>
*/
fn split_commas(source: &Source, range: (usize, usize)) -> Vec<(usize, usize)> {
    split_top(source, range, ",")
}

/** Split a range at a top-level operator
 * Input
    - source: &Source - file
    - range: (usize, usize) - tokens
    - operator: &str - separator
 * Output
    - Vec<(usize, usize)> (one part when it does not occur; none for an empty range)
*/
fn split_top(source: &Source, range: (usize, usize), operator: &str) -> Vec<(usize, usize)> {
    let mut parts = Vec::new();
    let mut start = range.0;
    let mut index = range.0;
    while index < range.1 {
        let token = &source.tokens[index];
        if token.kind == Kind::Punct && matches!(token.text.as_str(), "(" | "[" | "{") {
            index = source.partner[index].map_or(index + 1, |close| close + 1);
            continue;
        }
        if token.kind == Kind::Punct && token.text == operator {
            parts.push((start, index));
            start = index + 1;
        }
        index += 1;
    }
    if start < range.1 {
        parts.push((start, range.1));
    }
    parts
}

/** Remove parentheses that wrap a whole range
 * Input
    - source: &Source - file
    - range: (usize, usize) - tokens
 * Output
    - (usize, usize)
*/
fn trim_parens(source: &Source, mut range: (usize, usize)) -> (usize, usize) {
    while range.1 > range.0 + 1
        && source.tokens[range.0].text == "("
        && source.partner[range.0] == Some(range.1 - 1)
    {
        range = (range.0 + 1, range.1 - 1);
    }
    range
}

/** Group arrivals by the argument texts they bound to each key
 * Input
    - keys: &[String] - the protected call's argument keys
    - arrival: &Arrival - a path reaching the operation
 * Output
    - BTreeMap<String, String> key to argument text
*/
pub(crate) fn bindings(keys: &[String], arrival: &Arrival) -> BTreeMap<String, String> {
    keys.iter()
        .zip(arrival.args.iter())
        .filter(|(key, _)| key.as_str() != "_")
        .map(|(key, arg)| (key.clone(), arg.clone()))
        .collect()
}

/** Where a function is defined
 * Fields
    - file: String - repository path
    - line: usize - 1-based line
    - params: usize - number of parameters
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Definition {
    pub(crate) file: String,
    pub(crate) line: usize,
    pub(crate) params: usize,
}

/** Index the named functions of source files
 * Input
    - files: &[(String, String)] - (repository path, text)
 * Output
    - BTreeMap<String, Vec<Definition>> definitions by name
*/
pub(crate) fn index(files: &[(String, String)]) -> BTreeMap<String, Vec<Definition>> {
    let analysis_files = files.to_vec();
    let sources = analysis_files
        .iter()
        .map(|(path, text)| {
            let tokens = tokenize(text);
            let partner = partners(&tokens);
            Source {
                path: path.clone(),
                tokens,
                partner,
                aliases: HashMap::new(),
            }
        })
        .collect::<Vec<_>>();
    let mut model = Model {
        starts: vec![HashMap::new(); sources.len()],
        sources,
        functions: Vec::new(),
        by_name: HashMap::new(),
        spec: Spec::default(),
        reaches: Vec::new(),
        relevant: Vec::new(),
        value_ref: false,
        bodies: HashMap::new(),
        stack: Vec::new(),
        work: 0,
        out: Analysis::default(),
        root: (String::new(), String::new()),
    };
    for file in 0..model.sources.len() {
        model.discover(file);
    }
    let mut definitions: BTreeMap<String, Vec<Definition>> = BTreeMap::new();
    for function in model
        .functions
        .iter()
        .filter(|function| !function.name.is_empty())
    {
        definitions
            .entry(function.name.clone())
            .or_default()
            .push(Definition {
                file: model.sources[function.file].path.clone(),
                line: function.line,
                params: function.params.len(),
            });
    }
    definitions
}
