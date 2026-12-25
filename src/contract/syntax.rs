// AgentScript 'contract' blocks: the tokenizer, the parser with line-and-column diagnostics, and
// the canonical formatter. Like the policy blocks of src/governance/policy.rs, every command ends
// with ';' and '#' or '//' starts a comment (comments never become policy). The grammar:
//
//   contract NAME on flow FLOW {
//     owner "TEAM";                         scope "GLOB"[, "GLOB"];
//     key KEY[, KEY];                       protect OP(KEY|_, ...);
//     invalidate CALL(KEY|_, ...)[, ...];   tests node "PATH";
//     gate pre-edit|post-edit|merge|runtime;
//     rule ID ["TITLE"] ASSERTION [blocking|advisory] [evidence METHOD[, METHOD]] [remediation "TEXT"];
//   }
//
//   ASSERTION: before OP require CHECK(KEY|_, ...) [== true|false]
//            | forbid OP from "GLOB"          | once OP per KEY[, KEY]
//            | elapsed DURATION from EVENT to OP   (DURATION: 30s, 240m, 4h, 1d)
//            | preserve FIELD                 | require_test "NAME"     | approval ROLE
//
// Anything else (comparisons, arithmetic, quantifiers) is refused with an explanation, never
// approximated.

use super::model::{Assertion, Call, Contract, Diagnostic, Method, Rule, Severity, Stage, Tests};

/** One token of contract source
 * Fields
    - text: String - the word, the punctuation, or the unquoted string
    - quoted: bool - a string literal
    - line: usize - 1-based line
    - column: usize - 1-based column
*/
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    text: String,
    quoted: bool,
    line: usize,
    column: usize,
}

/** Words that would quantify over values: not supported, explained instead */
const QUANTIFIERS: &[&str] = &["forall", "for_all", "exists", "any", "every", "all", "some"];

/** Operators of arbitrary expressions: not supported, explained instead */
const OPERATORS: &[&str] = &["!=", ">", "<", ">=", "<=", "&&", "||", "+", "*", "!"];

/** Split contract source into tokens
 * Input
    - text: &str - source
 * Output
    - (Vec<Token>, Vec<Diagnostic>) tokens and lexical errors (an unterminated string)
*/
fn tokenize(text: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut tokens = Vec::new();
    let mut diagnostics = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let chars = raw.chars().collect::<Vec<_>>();
        let mut at = 0;
        while at < chars.len() {
            let character = chars[at];
            let column = at + 1;
            if character.is_whitespace() {
                at += 1;
            } else if character == '#' || (character == '/' && chars.get(at + 1) == Some(&'/')) {
                break;
            } else if character == '"' {
                let mut value = String::new();
                let mut closed = false;
                at += 1;
                while at < chars.len() {
                    match chars[at] {
                        '\\' if at + 1 < chars.len() => {
                            value.push(chars[at + 1]);
                            at += 2;
                        }
                        '"' => {
                            closed = true;
                            at += 1;
                            break;
                        }
                        other => {
                            value.push(other);
                            at += 1;
                        }
                    }
                }
                if !closed {
                    diagnostics.push(Diagnostic::error(
                        "UNTERMINATED_STRING",
                        line,
                        column,
                        "this string has no closing quote",
                        "close it with \" on the same line",
                    ));
                }
                tokens.push(Token {
                    text: value,
                    quoted: true,
                    line,
                    column,
                });
            } else if is_word(character) {
                let start = at;
                while at < chars.len() && is_word(chars[at]) {
                    at += 1;
                }
                tokens.push(Token {
                    text: chars[start..at].iter().collect(),
                    quoted: false,
                    line,
                    column,
                });
            } else {
                let pair = chars
                    .get(at..at + 2)
                    .map(|pair| pair.iter().collect::<String>());
                let text = match pair.as_deref() {
                    Some(two @ ("==" | "!=" | ">=" | "<=" | "&&" | "||")) => two.to_string(),
                    _ => character.to_string(),
                };
                at += text.chars().count();
                tokens.push(Token {
                    text,
                    quoted: false,
                    line,
                    column,
                });
            }
        }
    }
    (tokens, diagnostics)
}

/** Report whether a character belongs to a word (names, keys, rule IDs, stages, durations)
 * Input
    - character: char - character
 * Output
    - bool
*/
fn is_word(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-' | '@' | '$')
}

/** Report whether a word is an identifier (a name or a dotted key)
 * Input
    - word: &str - word
 * Output
    - bool
*/
pub(crate) fn is_name(word: &str) -> bool {
    let mut chars = word.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_' || first == '$')
        && word.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        })
}

/** Report whether a word is a rule identifier (letters, digits, '-', '_', starting with a letter)
 * Input
    - word: &str - word
 * Output
    - bool
*/
fn is_rule_id(word: &str) -> bool {
    word.len() <= 40
        && word.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/** Read a duration word (30s, 240m, 4h, 1d, 500ms)
 * Input
    - word: &str - word
 * Output
    - Result<u64, &'static str> milliseconds, or the reason code (UNITS_MISSING, UNITS_INCONSISTENT)
*/
pub(crate) fn duration(word: &str) -> Result<u64, &'static str> {
    let digits = word
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    let unit = &word[digits.len()..];
    let amount = digits.parse::<u64>().map_err(|_| "UNITS_INCONSISTENT")?;
    let scale = match unit {
        "" => return Err("UNITS_MISSING"),
        "ms" => 1,
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => return Err("UNITS_INCONSISTENT"),
    };
    if amount == 0 {
        return Err("UNITS_INCONSISTENT");
    }
    amount.checked_mul(scale).ok_or("UNITS_INCONSISTENT")
}

/** A cursor over the tokens of one file
 * Fields
    - tokens: Vec<Token> - tokens
    - at: usize - the next token
    - diagnostics: Vec<Diagnostic> - findings so far
*/
struct Parser {
    tokens: Vec<Token>,
    at: usize,
    diagnostics: Vec<Diagnostic>,
}

/** The result of parsing a file
 * Fields
    - contracts: Vec<Contract> - contracts that parsed (a contract with an error is still returned
      when its header parsed, so the editor can show it; it is never enforceable)
    - diagnostics: Vec<Diagnostic> - syntax findings, in source order
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Parsed {
    pub(crate) contracts: Vec<Contract>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/** Parse AgentScript source holding contract blocks
 * Input
    - text: &str - source
 * Output
    - Parsed
*/
pub(crate) fn parse(text: &str) -> Parsed {
    let (tokens, diagnostics) = tokenize(text);
    let mut parser = Parser {
        tokens,
        at: 0,
        diagnostics,
    };
    let mut contracts = Vec::new();
    while parser.peek().is_some() {
        if let Some(contract) = parser.contract() {
            contracts.push(contract);
        }
    }
    if contracts.is_empty() && parser.diagnostics.is_empty() {
        parser.diagnostics.push(Diagnostic::error(
            "NO_CONTRACT",
            1,
            1,
            "the file holds no contract block",
            "start with: contract NAME on flow FLOW { ... }",
        ));
    }
    let mut diagnostics = parser.diagnostics;
    diagnostics.sort_by_key(|diagnostic| (diagnostic.line, diagnostic.column));
    Parsed {
        contracts,
        diagnostics,
    }
}

impl Parser {
    /** The next token without consuming it
     * Input
        - None (uses self)
     * Output
        - Option<&Token>
    */
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    /** Consume the next token
     * Input
        - None (uses self)
     * Output
        - Option<Token>
    */
    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        token
    }

    /** The position of the next token (or of the last one at the end)
     * Input
        - None (uses self)
     * Output
        - (usize, usize) line and column
    */
    fn here(&self) -> (usize, usize) {
        self.peek()
            .or_else(|| self.tokens.last())
            .map_or((1, 1), |token| (token.line, token.column))
    }

    /** Record an error at the next token
     * Input
        - code: &str - reason code
        - message: String - message
        - hint: &str - fix
     * Output
        - None
    */
    fn fail(&mut self, code: &str, message: String, hint: &str) {
        let (line, column) = self.here();
        self.diagnostics
            .push(Diagnostic::error(code, line, column, message, hint));
    }

    /** Report whether the next token is this unquoted word or punctuation
     * Input
        - text: &str - expected text
     * Output
        - bool
    */
    fn at_word(&self, text: &str) -> bool {
        self.peek()
            .is_some_and(|token| !token.quoted && token.text == text)
    }

    /** Consume an expected word or punctuation, recording an error when it is not there
     * Input
        - text: &str - expected text
        - hint: &str - fix
     * Output
        - bool consumed
    */
    fn expect(&mut self, text: &str, hint: &str) -> bool {
        if self.at_word(text) {
            self.at += 1;
            true
        } else {
            let found = self
                .peek()
                .map_or("the end of the file".to_string(), |token| {
                    format!("'{}'", token.text)
                });
            self.fail(
                "SYNTAX",
                format!("expected '{text}' but found {found}"),
                hint,
            );
            false
        }
    }

    /** Consume a name, recording an error when the next token is not one
     * Input
        - what: &str - what the name is
     * Output
        - Option<String>
    */
    fn name(&mut self, what: &str) -> Option<String> {
        match self.peek() {
            Some(token) if !token.quoted && is_name(&token.text) => {
                let text = token.text.clone();
                self.at += 1;
                Some(text)
            }
            _ => {
                self.fail(
                    "SYNTAX",
                    format!("expected {what}"),
                    "names start with a letter and use letters, digits, '_' and '.'",
                );
                None
            }
        }
    }

    /** Consume a string literal
     * Input
        - what: &str - what the string is
     * Output
        - Option<String>
    */
    fn string(&mut self, what: &str) -> Option<String> {
        match self.peek() {
            Some(token) if token.quoted => {
                let text = token.text.clone();
                self.at += 1;
                Some(text)
            }
            _ => {
                self.fail(
                    "SYNTAX",
                    format!("expected {what} in double quotes"),
                    "write it as \"...\"",
                );
                None
            }
        }
    }

    /** Skip to just past the next ';' (or to a '}' that closes the contract), after an error
     * Input
        - None (uses self)
     * Output
        - None
    */
    fn recover(&mut self) {
        while let Some(token) = self.peek() {
            let (closing, end) = (
                !token.quoted && token.text == "}",
                !token.quoted && token.text == ";",
            );
            if closing {
                return;
            }
            self.at += 1;
            if end {
                return;
            }
        }
    }

    /** A comma-separated list of items
     * Input
        - item: impl FnMut(&mut Parser) -> Option<T> - one item
     * Output
        - Option<Vec<T>>
    */
    fn list<T>(&mut self, mut item: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let mut items = vec![item(self)?];
        while self.at_word(",") {
            self.at += 1;
            items.push(item(self)?);
        }
        Some(items)
    }

    /** A call shape NAME(ARG, ...) whose arguments are keys or '_'
     * Input
        - what: &str - what the call is
     * Output
        - Option<Call>
    */
    fn call(&mut self, what: &str) -> Option<Call> {
        let name = self.name(what)?;
        if !self.at_word("(") {
            self.fail(
                "UNSUPPORTED_EXPRESSION",
                format!("'{name}' is a value, not a call: a rule can only rely on what a check call returns or what an event records"),
                "name the check that establishes it, such as ownsTicket(ticket.id, _) == true",
            );
            return None;
        }
        self.at += 1;
        let mut args = Vec::new();
        if !self.at_word(")") {
            args = self.list(|parser| match parser.peek() {
                Some(token) if !token.quoted && (token.text == "_" || is_name(&token.text)) => {
                    let text = token.text.clone();
                    parser.at += 1;
                    Some(text)
                }
                _ => {
                    parser.fail(
                        "UNSUPPORTED_EXPRESSION",
                        "a call argument must be a declared key or '_'".into(),
                        "bind the argument to a key (key ticket.id; ... check(ticket.id)) or write '_' for any value",
                    );
                    None
                }
            })?;
        }
        if let Some(token) = self.peek().filter(|token| {
            !token.quoted && (OPERATORS.contains(&token.text.as_str()) || token.text == "-")
        }) {
            let operator = token.text.clone();
            self.fail(
                "UNSUPPORTED_EXPRESSION",
                format!("'{operator}' in an argument is not supported: arguments are keys, never computed values"),
                "bind the argument to a key; a check on a computed value is a different subject",
            );
            return None;
        }
        if !self.expect(")", "close the argument list") {
            return None;
        }
        Some(Call { name, args })
    }

    /** One contract block
     * Input
        - None (uses self)
     * Output
        - Option<Contract>
    */
    fn contract(&mut self) -> Option<Contract> {
        let (line, _) = self.here();
        if !self.at_word("contract") {
            let found = self
                .peek()
                .map(|token| token.text.clone())
                .unwrap_or_default();
            self.fail(
                "SYNTAX",
                format!("expected 'contract' but found '{found}'"),
                "a contract file holds only contract blocks",
            );
            // Skip to the next contract keyword
            self.at += 1;
            while self.peek().is_some() && !self.at_word("contract") {
                self.at += 1;
            }
            return None;
        }
        self.at += 1;
        let name = self.name("the contract name")?;
        let header = self.expect("on", "write: contract NAME on flow FLOW {")
            && self.expect("flow", "write: contract NAME on flow FLOW {");
        let flow = if header {
            self.name("the flow id")
        } else {
            None
        };
        if !self.expect("{", "open the contract body with {") {
            self.recover();
        }
        let mut contract = Contract {
            name,
            flow: flow.unwrap_or_default(),
            owner: String::new(),
            scope: Vec::new(),
            keys: Vec::new(),
            protect: Call {
                name: String::new(),
                args: Vec::new(),
            },
            invalidate: Vec::new(),
            rules: Vec::new(),
            tests: None,
            gate: Stage::Merge,
            line,
        };
        let mut gate_given = false;
        loop {
            match self.peek() {
                None => {
                    self.fail(
                        "SYNTAX",
                        format!("contract {} is not closed", contract.name),
                        "close it with }",
                    );
                    break;
                }
                Some(token) if !token.quoted && token.text == "}" => {
                    self.at += 1;
                    break;
                }
                Some(_) => {
                    if !self.command(&mut contract, &mut gate_given) {
                        self.recover();
                    }
                }
            }
        }
        Some(contract)
    }

    /** One command of a contract body, up to and including its ';'
     * Input
        - contract: &mut Contract - the contract being built
        - gate_given: &mut bool - a gate command was seen
     * Output
        - bool parsed (false: an error was recorded and the caller recovers)
    */
    fn command(&mut self, contract: &mut Contract, gate_given: &mut bool) -> bool {
        let Some(word) = self.next() else {
            return false;
        };
        let ok = match word.text.as_str() {
            "owner" if !word.quoted => self
                .string("the owner")
                .map(|owner| contract.owner = owner)
                .is_some(),
            "scope" if !word.quoted => self
                .list(|parser| parser.string("a repository glob"))
                .map(|globs| contract.scope.extend(globs))
                .is_some(),
            "key" | "keys" if !word.quoted => self
                .list(|parser| parser.name("a subject key"))
                .map(|keys| contract.keys.extend(keys))
                .is_some(),
            "protect" if !word.quoted => self
                .call("the protected operation")
                .map(|call| contract.protect = call)
                .is_some(),
            "invalidate" if !word.quoted => self
                .list(|parser| parser.call("a state-changing call"))
                .map(|calls| contract.invalidate.extend(calls))
                .is_some(),
            "tests" if !word.quoted => {
                let adapter = self.name("a test adapter");
                let path = self.string("the test path");
                match (adapter, path) {
                    (Some(adapter), Some(path)) => {
                        contract.tests = Some(Tests { adapter, path });
                        true
                    }
                    _ => false,
                }
            }
            "gate" if !word.quoted => match self.next() {
                Some(stage) => match Stage::parse(&stage.text) {
                    Some(stage) => {
                        if *gate_given {
                            self.at -= 1;
                            self.fail(
                                "DUPLICATE_GATE",
                                "the contract already has a gate".into(),
                                "keep one gate command",
                            );
                            self.at += 1;
                        }
                        *gate_given = true;
                        contract.gate = stage;
                        true
                    }
                    None => {
                        self.at -= 1;
                        self.fail(
                            "SYNTAX",
                            format!("'{}' is not a stage", stage.text),
                            "use pre-edit, post-edit, merge, or runtime",
                        );
                        false
                    }
                },
                None => false,
            },
            "rule" if !word.quoted => match self.rule(word.line) {
                Some(rule) => {
                    contract.rules.push(rule);
                    true
                }
                None => false,
            },
            other => {
                self.at -= 1;
                self.fail(
                    "SYNTAX",
                    format!("'{other}' is not a contract command"),
                    "use owner, scope, key, protect, invalidate, tests, gate, or rule",
                );
                self.at += 1;
                false
            }
        };
        ok && self.expect(";", "end every command with ;")
    }

    /** A rule: ID, optional title, assertion, and options
     * Input
        - line: usize - line of the 'rule' word
     * Output
        - Option<Rule>
    */
    fn rule(&mut self, line: usize) -> Option<Rule> {
        let id = match self.peek() {
            Some(token) if !token.quoted && is_rule_id(&token.text) => {
                let text = token.text.clone();
                self.at += 1;
                text
            }
            _ => {
                self.fail(
                    "SYNTAX",
                    "expected a rule ID such as ESC-02".into(),
                    "rule IDs are stable: letters, digits, '-' and '_', starting with a letter",
                );
                return None;
            }
        };
        let title = if self.peek().is_some_and(|token| token.quoted) {
            self.string("the title")?
        } else {
            String::new()
        };
        let assertion = self.assertion()?;
        let mut rule = Rule {
            id,
            title,
            evidence: vec![assertion.supported()[0]],
            assertion,
            severity: Severity::Blocking,
            remediation: String::new(),
            line,
        };
        while let Some(token) = self.peek().cloned() {
            if token.quoted || token.text == ";" || token.text == "}" {
                break;
            }
            self.at += 1;
            match token.text.as_str() {
                "blocking" => rule.severity = Severity::Blocking,
                "advisory" => rule.severity = Severity::Advisory,
                "remediation" => rule.remediation = self.string("the remediation")?,
                "evidence" => {
                    let methods = self.list(|parser| {
                        let word = parser.next()?;
                        let method = match word.text.as_str() {
                            "static" => Method::Static,
                            "trace" => Method::Trace,
                            "test" => Method::Test,
                            "approval" => Method::Approval,
                            other => {
                                parser.at -= 1;
                                parser.fail(
                                    "SYNTAX",
                                    format!("'{other}' is not an evidence method"),
                                    "use static, trace, test, or approval",
                                );
                                return None;
                            }
                        };
                        Some(method)
                    })?;
                    rule.evidence = methods;
                }
                other if OPERATORS.contains(&other) => {
                    self.at -= 1;
                    self.fail("UNSUPPORTED_EXPRESSION", format!("'{other}' is not supported: rules compare one check result with true or false"), "split the condition into separate required checks");
                    return None;
                }
                other => {
                    self.at -= 1;
                    self.fail(
                        "SYNTAX",
                        format!("'{other}' is not a rule option"),
                        "options are blocking, advisory, evidence METHOD, and remediation \"TEXT\"",
                    );
                    return None;
                }
            }
        }
        rule.evidence.sort();
        rule.evidence.dedup();
        Some(rule)
    }

    /** The assertion of a rule
     * Input
        - None (uses self)
     * Output
        - Option<Assertion>
    */
    fn assertion(&mut self) -> Option<Assertion> {
        let Some(word) = self.peek().cloned() else {
            self.fail(
                "SYNTAX",
                "expected an assertion".into(),
                "use before, forbid, once, elapsed, preserve, require_test, or approval",
            );
            return None;
        };
        if QUANTIFIERS.contains(&word.text.as_str()) {
            self.fail(
                "UNSUPPORTED_QUANTIFIER",
                format!("'{}' quantifies over values, which a contract cannot observe or bound", word.text),
                "a rule already applies to every modeled path and every correlated subject; state the property for one subject",
            );
            return None;
        }
        self.at += 1;
        match word.text.as_str() {
            "before" => {
                let before = self.name("the protected operation")?;
                if !self.expect("require", "write: before OP require CHECK(KEY) == true") {
                    return None;
                }
                let check = self.call("a check call")?;
                let mut expect = true;
                if self.at_word("==") {
                    self.at += 1;
                    match self.next() {
                        Some(token) if token.text == "true" => expect = true,
                        Some(token) if token.text == "false" => expect = false,
                        _ => {
                            self.at -= 1;
                            self.fail(
                                "UNSUPPORTED_EXPRESSION",
                                "a check result can only be compared with true or false".into(),
                                "write == true or == false",
                            );
                            return None;
                        }
                    }
                } else if let Some(token) = self
                    .peek()
                    .filter(|token| OPERATORS.contains(&token.text.as_str()))
                {
                    let operator = token.text.clone();
                    self.fail("UNSUPPORTED_EXPRESSION", format!("'{operator}' is not supported: a required check compares the check's result with true or false"), "move the comparison into the check function and require it == true");
                    return None;
                }
                Some(Assertion::RequiredCheck {
                    before,
                    check,
                    expect,
                })
            }
            "forbid" => {
                let target = self.name("the protected operation")?;
                if !self.expect("from", "write: forbid OP from \"GLOB\"") {
                    return None;
                }
                let from = self.string("the files it must not be reached from")?;
                Some(Assertion::Forbid { target, from })
            }
            "once" => {
                let target = self.name("the protected operation")?;
                if !self.expect("per", "write: once OP per KEY, KEY") {
                    return None;
                }
                let per = self.list(|parser| parser.name("a subject key"))?;
                Some(Assertion::Once { target, per })
            }
            "elapsed" => {
                let token = self.next()?;
                let millis = match duration(&token.text) {
                    Ok(millis) => millis,
                    Err(code) => {
                        self.at -= 1;
                        self.fail(code, format!("'{}' is not a duration", token.text), "write a positive number with one unit: ms, s, m, h, or d (such as 240m)");
                        return None;
                    }
                };
                if !self.expect("from", "write: elapsed 240m from EVENT to OP") {
                    return None;
                }
                let from = self.name("the starting event")?;
                if !self.expect("to", "write: elapsed 240m from EVENT to OP") {
                    return None;
                }
                let to = self.name("the operation")?;
                Some(Assertion::Elapsed {
                    from,
                    to,
                    millis,
                    text: token.text,
                })
            }
            "preserve" => Some(Assertion::Preserve {
                field: self.name("the preserved field")?,
            }),
            "require_test" => Some(Assertion::RequireTest {
                name: self.string("the test name")?,
            }),
            "approval" => Some(Assertion::Approval {
                role: self.name("the approving role (owner)")?,
            }),
            other => {
                self.at -= 1;
                self.fail(
                    "SYNTAX",
                    format!("'{other}' is not an assertion"),
                    "use before, forbid, once, elapsed, preserve, require_test, or approval",
                );
                None
            }
        }
    }
}

/** Quote a string for AgentScript
 * Input
    - text: &str - text
 * Output
    - String
*/
fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/** Render a call shape
 * Input
    - call: &Call - call
 * Output
    - String
*/
pub(crate) fn render_call(call: &Call) -> String {
    format!("{}({})", call.name, call.args.join(", "))
}

/** Render the assertion of a rule
 * Input
    - assertion: &Assertion - assertion
 * Output
    - String
*/
pub(crate) fn render_assertion(assertion: &Assertion) -> String {
    match assertion {
        Assertion::RequiredCheck {
            before,
            check,
            expect,
        } => {
            format!("before {before} require {} == {expect}", render_call(check))
        }
        Assertion::Forbid { target, from } => format!("forbid {target} from {}", quote(from)),
        Assertion::Once { target, per } => format!("once {target} per {}", per.join(", ")),
        Assertion::Elapsed { from, to, text, .. } => format!("elapsed {text} from {from} to {to}"),
        Assertion::Preserve { field } => format!("preserve {field}"),
        Assertion::RequireTest { name } => format!("require_test {}", quote(name)),
        Assertion::Approval { role } => format!("approval {role}"),
    }
}

/** Render one rule as its AgentScript command (without indentation)
 * Input
    - rule: &Rule - rule
 * Output
    - String
*/
pub(crate) fn render_rule(rule: &Rule) -> String {
    let mut text = format!("rule {}", rule.id);
    if !rule.title.is_empty() {
        text.push(' ');
        text.push_str(&quote(&rule.title));
    }
    text.push(' ');
    text.push_str(&render_assertion(&rule.assertion));
    text.push_str(match rule.severity {
        Severity::Blocking => " blocking",
        Severity::Advisory => " advisory",
    });
    if rule.evidence != [rule.assertion.supported()[0]] {
        let methods = rule
            .evidence
            .iter()
            .map(|method| method.word())
            .collect::<Vec<_>>();
        text.push_str(&format!(" evidence {}", methods.join(", ")));
    }
    if !rule.remediation.is_empty() {
        text.push_str(&format!(" remediation {}", quote(&rule.remediation)));
    }
    text.push(';');
    text
}

/** Format contracts canonically (the formatter; parse(format(c)) gives c back)
 * Input
    - contracts: &[Contract] - contracts
 * Output
    - String
*/
pub(crate) fn format(contracts: &[Contract]) -> String {
    let mut out = String::new();
    for (index, contract) in contracts.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&format!(
            "contract {} on flow {} {{\n",
            contract.name, contract.flow
        ));
        if !contract.owner.is_empty() {
            out.push_str(&format!("  owner {};\n", quote(&contract.owner)));
        }
        if !contract.scope.is_empty() {
            let globs = contract
                .scope
                .iter()
                .map(|glob| quote(glob))
                .collect::<Vec<_>>();
            out.push_str(&format!("  scope {};\n", globs.join(", ")));
        }
        if !contract.keys.is_empty() {
            out.push_str(&format!("  key {};\n", contract.keys.join(", ")));
        }
        if !contract.protect.name.is_empty() {
            out.push_str(&format!("  protect {};\n", render_call(&contract.protect)));
        }
        if !contract.invalidate.is_empty() {
            let calls = contract
                .invalidate
                .iter()
                .map(render_call)
                .collect::<Vec<_>>();
            out.push_str(&format!("  invalidate {};\n", calls.join(", ")));
        }
        if let Some(tests) = &contract.tests {
            out.push_str(&format!(
                "  tests {} {};\n",
                tests.adapter,
                quote(&tests.path)
            ));
        }
        for rule in &contract.rules {
            out.push_str(&format!("  {}\n", render_rule(rule)));
        }
        out.push_str(&format!("  gate {};\n}}\n", contract.gate.word()));
    }
    out
}
