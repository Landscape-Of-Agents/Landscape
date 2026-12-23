// A tokenizer for TypeScript and JavaScript, the input of the anchor extractor. It keeps every
// token's byte span and line, drops comments (so text written in a comment can never become an
// entity, a fact, or policy), and reads string, template, and regular-expression literals as single
// tokens. A template literal with an interpolation is flagged as dynamic, because what it evaluates
// to is not known without running the program.

/** What a token is
 * Variants
    - Ident - an identifier or keyword
    - Punct - punctuation or an operator (multi-character operators are one token)
    - Str - a quoted string literal
    - Template - a template literal (backquotes)
    - Number - a numeric literal
    - Regex - a regular-expression literal
*/
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Ident,
    Punct,
    Str,
    Template,
    Number,
    Regex,
}

/** One token
 * Fields
    - kind: Kind - what it is
    - text: String - the exact source text (with quotes for literals)
    - start: usize - byte offset of the first character
    - end: usize - byte offset just past the token
    - line: usize - 1-based line of the first character
    - dynamic: bool - a template literal with an interpolation
*/
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) kind: Kind,
    pub(crate) text: String,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) line: usize,
    pub(crate) dynamic: bool,
}

impl Token {
    /** Report whether the token is a given punctuation or identifier
     * Input
        - text: &str - expected text
     * Output
        - bool
    */
    pub(crate) fn is(&self, text: &str) -> bool {
        matches!(self.kind, Kind::Punct | Kind::Ident) && self.text == text
    }

    /** The content of a string or template literal without its quotes
     * Input
        - None (uses self)
     * Output
        - Option<&str>, None for other tokens
    */
    pub(crate) fn literal(&self) -> Option<&str> {
        match self.kind {
            Kind::Str | Kind::Template if self.text.len() >= 2 => {
                Some(&self.text[1..self.text.len() - 1])
            }
            _ => None,
        }
    }
}

/** Multi-character operators, longest first */
const OPERATORS: &[&str] = &[
    ">>>=", "...", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "=>", "==", "!=",
    "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
    "**", "<<", ">>",
];

/** Identifiers after which a '/' starts a regular expression, not a division */
const REGEX_AFTER_WORDS: &[&str] = &[
    "return",
    "typeof",
    "instanceof",
    "in",
    "of",
    "new",
    "delete",
    "void",
    "throw",
    "case",
    "do",
    "else",
    "yield",
    "await",
];

/** Check whether a character can start an identifier
 * Input
    - character: char - character
 * Output
    - bool
*/
fn ident_start(character: char) -> bool {
    character.is_alphabetic() || character == '_' || character == '$'
}

/** Check whether a character can continue an identifier
 * Input
    - character: char - character
 * Output
    - bool
*/
fn ident_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || character == '$'
}

/** Decide whether a '/' at this point starts a regular expression, from the previous token
 * Input
    - previous: Option<&Token> - the token before it
 * Output
    - bool
*/
fn regex_allowed(previous: Option<&Token>) -> bool {
    match previous {
        None => true,
        Some(token) => match token.kind {
            Kind::Ident => REGEX_AFTER_WORDS.contains(&token.text.as_str()),
            Kind::Punct => !matches!(token.text.as_str(), ")" | "]" | "}" | "++" | "--"),
            _ => false,
        },
    }
}

/** Tokenize TypeScript or JavaScript source; comments are skipped, an unterminated literal ends
 * at the end of the text
 * Input
    - text: &str - source
 * Output
    - Vec<Token> in source order
*/
pub(crate) fn tokenize(text: &str) -> Vec<Token> {
    let chars = text.char_indices().collect::<Vec<_>>();
    let byte_at = |index: usize| chars.get(index).map_or(text.len(), |(byte, _)| *byte);
    let mut tokens: Vec<Token> = Vec::new();
    let mut index = 0;
    let mut line = 1;
    while index < chars.len() {
        let (start, character) = chars[index];
        let next = chars.get(index + 1).map(|(_, next)| *next);
        if character == '\n' {
            line += 1;
            index += 1;
            continue;
        }
        if character.is_whitespace() {
            index += 1;
            continue;
        }
        // Comments: skipped, keeping the line count
        if character == '/' && next == Some('/') {
            while index < chars.len() && chars[index].1 != '\n' {
                index += 1;
            }
            continue;
        }
        if character == '/' && next == Some('*') {
            index += 2;
            while index < chars.len()
                && !(chars[index].1 == '*' && chars.get(index + 1).map(|(_, c)| *c) == Some('/'))
            {
                if chars[index].1 == '\n' {
                    line += 1;
                }
                index += 1;
            }
            index = (index + 2).min(chars.len());
            continue;
        }
        let first_line = line;
        let push = |tokens: &mut Vec<Token>, kind: Kind, end: usize, dynamic: bool| {
            tokens.push(Token {
                kind,
                text: text[start..end].to_string(),
                start,
                end,
                line: first_line,
                dynamic,
            });
        };
        if ident_start(character) {
            let mut cursor = index + 1;
            while cursor < chars.len() && ident_part(chars[cursor].1) {
                cursor += 1;
            }
            push(&mut tokens, Kind::Ident, byte_at(cursor), false);
            index = cursor;
            continue;
        }
        if character.is_ascii_digit()
            || (character == '.' && next.is_some_and(|next| next.is_ascii_digit()))
        {
            let mut cursor = index + 1;
            while cursor < chars.len()
                && (chars[cursor].1.is_ascii_alphanumeric()
                    || chars[cursor].1 == '.'
                    || chars[cursor].1 == '_')
            {
                cursor += 1;
            }
            push(&mut tokens, Kind::Number, byte_at(cursor), false);
            index = cursor;
            continue;
        }
        if character == '"' || character == '\'' {
            let mut cursor = index + 1;
            while cursor < chars.len() && chars[cursor].1 != character && chars[cursor].1 != '\n' {
                if chars[cursor].1 == '\\' {
                    cursor += 1;
                }
                cursor += 1;
            }
            let end = (cursor + 1).min(chars.len());
            push(&mut tokens, Kind::Str, byte_at(end), false);
            index = end;
            continue;
        }
        if character == '`' {
            // A template literal, with nested expressions in ${...} (which may hold strings and
            // further templates); braces are balanced to find the closing backquote
            let mut cursor = index + 1;
            let mut dynamic = false;
            let mut depth = 0usize;
            while cursor < chars.len() {
                let current = chars[cursor].1;
                if current == '\n' {
                    line += 1;
                }
                if current == '\\' {
                    cursor += 2;
                    continue;
                }
                if depth == 0 && current == '`' {
                    break;
                }
                if current == '$' && chars.get(cursor + 1).map(|(_, c)| *c) == Some('{') {
                    dynamic = true;
                    depth += 1;
                    cursor += 2;
                    continue;
                }
                if depth > 0 && current == '{' {
                    depth += 1;
                } else if depth > 0 && current == '}' {
                    depth -= 1;
                }
                cursor += 1;
            }
            let end = (cursor + 1).min(chars.len());
            push(&mut tokens, Kind::Template, byte_at(end), dynamic);
            index = end;
            continue;
        }
        if character == '/' && regex_allowed(tokens.last()) {
            let mut cursor = index + 1;
            let mut class = false;
            while cursor < chars.len() && chars[cursor].1 != '\n' {
                match chars[cursor].1 {
                    '\\' => cursor += 1,
                    '[' => class = true,
                    ']' => class = false,
                    '/' if !class => break,
                    _ => {}
                }
                cursor += 1;
            }
            cursor = (cursor + 1).min(chars.len());
            while cursor < chars.len() && chars[cursor].1.is_ascii_alphabetic() {
                cursor += 1;
            }
            push(&mut tokens, Kind::Regex, byte_at(cursor), false);
            index = cursor;
            continue;
        }
        let rest = &text[start..];
        let operator = OPERATORS
            .iter()
            .find(|operator| rest.starts_with(**operator))
            .copied();
        let length = operator.map_or(1, |operator| operator.chars().count());
        push(&mut tokens, Kind::Punct, byte_at(index + length), false);
        index += length;
    }
    tokens
}

/** For every opening bracket ('(', '[', '{'), the index of its closing partner, and the reverse
 * Input
    - tokens: &[Token] - tokens
 * Output
    - Vec<Option<usize>> partner of each token, None for other tokens and unbalanced brackets
*/
pub(crate) fn partners(tokens: &[Token]) -> Vec<Option<usize>> {
    let mut partner = vec![None; tokens.len()];
    let mut stack: Vec<(usize, &str)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != Kind::Punct {
            continue;
        }
        match token.text.as_str() {
            "(" | "[" | "{" => stack.push((index, token.text.as_str())),
            ")" | "]" | "}" => {
                let expected = match token.text.as_str() {
                    ")" => "(",
                    "]" => "[",
                    _ => "{",
                };
                // Pop to the matching opener; unmatched openers in between stay unpaired
                if let Some(position) = stack.iter().rposition(|(_, open)| *open == expected) {
                    let (open, _) = stack[position];
                    stack.truncate(position);
                    partner[open] = Some(index);
                    partner[index] = Some(open);
                }
            }
            _ => {}
        }
    }
    partner
}

#[cfg(test)]
mod tests {
    use super::*;

    /** Check comments, literals, templates, regexes, and operators
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn tokenizes_typescript() {
        let source =
            "// allow edit\nconst a = `x ${b} y`; /* note */\nconst r = /a\\/b/g; a?.b === 'c';\n";
        let tokens = tokenize(source);
        let texts = tokens
            .iter()
            .map(|token| token.text.as_str())
            .collect::<Vec<_>>();
        assert!(!texts.iter().any(|text| text.contains("allow")));
        assert!(tokens
            .iter()
            .any(|token| token.kind == Kind::Template && token.dynamic));
        assert!(tokens
            .iter()
            .any(|token| token.kind == Kind::Regex && token.text == "/a\\/b/g"));
        assert!(texts.contains(&"?.") && texts.contains(&"==="));
        assert_eq!(tokens.last().unwrap().line, 3);
        let partner = partners(&tokenize("f(a[1], {b: (c)})"));
        assert_eq!(partner[1], Some(14));
        assert_eq!(partner[10], Some(12));
    }
}
