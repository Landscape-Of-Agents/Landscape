// SQL statements: the shape of a query (dialect, operation, statically named tables, parameter
// positions) without its literal values, shared by queries found in code and standalone .sql files.
// Nothing is executed. A statement whose text is composed at run time keeps only what its static
// parts show, and says what is uncertain.

use super::{
    language_of, module_of, source_digest, Adapter, Entity, EntityKind, Extraction, Fact,
    Resolution, Span, SqlShape, ANALYZER_VERSION,
};
use crate::trust::crypto::digest;

/** Words that open a statement this analysis recognizes */
const OPERATIONS: &[&str] = &["SELECT", "INSERT", "UPDATE", "DELETE", "WITH"];

/** Words after which a table name follows */
const TABLE_AFTER: &[&str] = &["FROM", "JOIN", "INTO", "UPDATE"];

/** Words that are never table names */
const NOT_TABLES: &[&str] = &[
    "SELECT", "WHERE", "SET", "VALUES", "ON", "AS", "LATERAL", "ONLY", "(", "DEFAULT",
];

/** Replace string literals and numbers with '?' and comments with spaces, keeping placeholders
 * Input
    - text: &str - statement text
 * Output
    - String without literal values
*/
pub(crate) fn without_literals(text: &str) -> String {
    let chars = text.chars().collect::<Vec<_>>();
    let mut output = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character == '-' && chars.get(index + 1) == Some(&'-') {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            output.push(' ');
            continue;
        }
        if character == '\'' {
            index += 1;
            while index < chars.len() {
                if chars[index] == '\'' && chars.get(index + 1) == Some(&'\'') {
                    index += 2;
                    continue;
                }
                if chars[index] == '\'' {
                    break;
                }
                index += 1;
            }
            index += 1;
            output.push_str("'?'");
            continue;
        }
        let previous = output.chars().last();
        if character.is_ascii_digit()
            && !previous.is_some_and(|previous| {
                previous.is_alphanumeric() || previous == '_' || previous == '$'
            })
        {
            while index < chars.len() && (chars[index].is_ascii_digit() || chars[index] == '.') {
                index += 1;
            }
            output.push('0');
            continue;
        }
        output.push(character);
        index += 1;
    }
    output
}

/** Report whether text is an SQL statement this analysis recognizes
 * Input
    - text: &str - candidate text
 * Output
    - bool
*/
pub(crate) fn looks_like_sql(text: &str) -> bool {
    let first = text
        .trim_start()
        .split(|character: char| !character.is_ascii_alphabetic())
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    OPERATIONS.contains(&first.as_str())
        && text.split_whitespace().count() >= 2
        && (text.to_ascii_uppercase().contains(" FROM ")
            || text.to_ascii_uppercase().contains("INTO ")
            || text.to_ascii_uppercase().starts_with("UPDATE")
            || text.to_ascii_uppercase().contains(" SET "))
}

/** Analyze a statement's shape; dynamic parts must already be replaced by a marker the caller
 * names, so they can be reported as uncertain targets
 * Input
    - text: &str - statement text (literal values are ignored)
    - dynamic: bool - the text is composed at run time
 * Output
    - SqlShape
*/
pub(crate) fn shape(text: &str, dynamic: bool) -> SqlShape {
    let clean = without_literals(text);
    let words = clean
        .split(|character: char| character.is_whitespace() || matches!(character, ',' | ';' | ')'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    let operation = words
        .first()
        .map(|word| word.trim_start_matches('(').to_ascii_uppercase())
        .filter(|word| OPERATIONS.contains(&word.as_str()))
        .unwrap_or_else(|| "UNKNOWN".into());
    let mut tables = Vec::new();
    let mut uncertain = Vec::new();
    for (index, word) in words.iter().enumerate() {
        if !TABLE_AFTER.contains(&word.to_ascii_uppercase().as_str()) {
            continue;
        }
        let Some(next) = words.get(index + 1) else {
            continue;
        };
        let next = next.trim_start_matches('(');
        if next.contains("${") || next.contains("__DYNAMIC__") {
            uncertain.push(format!(
                "the table after {} is chosen at run time",
                word.to_ascii_uppercase()
            ));
            continue;
        }
        if next.is_empty() || NOT_TABLES.contains(&next.to_ascii_uppercase().as_str()) {
            continue;
        }
        let name = next
            .trim_matches('"')
            .trim_end_matches(|character: char| !(character.is_alphanumeric() || character == '_'))
            .to_string();
        if !name.is_empty() && !tables.contains(&name) {
            tables.push(name);
        }
    }
    let mut parameters = Vec::new();
    let chars = clean.chars().collect::<Vec<_>>();
    let mut positional = 0;
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '$' if chars.get(index + 1).is_some_and(char::is_ascii_digit) => {
                let mut end = index + 1;
                while end < chars.len() && chars[end].is_ascii_digit() {
                    end += 1;
                }
                parameters.push(chars[index..end].iter().collect());
                index = end;
                continue;
            }
            '?' if !(index > 0 && chars[index - 1] == '\'') => {
                positional += 1;
                parameters.push(format!("?#{positional}"));
            }
            ':' if chars
                .get(index + 1)
                .is_some_and(|next| next.is_alphabetic())
                && !(index > 0 && chars[index - 1] == ':') =>
            {
                let mut end = index + 1;
                while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
                    end += 1;
                }
                parameters.push(chars[index..end].iter().collect());
                index = end;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    let dialect = if parameters
        .iter()
        .any(|parameter| parameter.starts_with('$'))
    {
        "postgresql"
    } else if parameters
        .iter()
        .any(|parameter| parameter.starts_with(':'))
    {
        "named"
    } else {
        "generic"
    };
    if dynamic && uncertain.is_empty() {
        uncertain.push("the statement is composed at run time; other parts may differ".into());
    }
    SqlShape {
        dialect: dialect.into(),
        operation,
        tables,
        parameters,
        dynamic,
        uncertainty: (!uncertain.is_empty()).then(|| uncertain.join("; ")),
    }
}

/** The facts a query shape supports
 * Input
    - shape: &SqlShape - shape
    - span: &Span - where the statement is
 * Output
    - Vec<Fact>
*/
pub(crate) fn facts(shape: &SqlShape, span: &Span) -> Vec<Fact> {
    let resolution = if shape.dynamic {
        Resolution::Partial
    } else {
        Resolution::Resolved
    };
    let mut facts = vec![
        Fact {
            kind: "operation".into(),
            value: shape.operation.clone(),
            span: span.clone(),
            resolution: Resolution::Resolved,
            note: None,
        },
        Fact {
            kind: "dialect".into(),
            value: shape.dialect.clone(),
            span: span.clone(),
            resolution: Resolution::Resolved,
            note: None,
        },
    ];
    for table in &shape.tables {
        facts.push(Fact {
            kind: "table".into(),
            value: table.clone(),
            span: span.clone(),
            resolution,
            note: shape.uncertainty.clone(),
        });
    }
    if shape.dynamic {
        facts.push(Fact {
            kind: "table".into(),
            value: "(composed at run time)".into(),
            span: span.clone(),
            resolution: Resolution::Partial,
            note: shape.uncertainty.clone(),
        });
    }
    for (position, parameter) in shape.parameters.iter().enumerate() {
        facts.push(Fact {
            kind: "parameter".into(),
            value: format!("{} at position {}", parameter, position + 1),
            span: span.clone(),
            resolution: Resolution::Resolved,
            note: None,
        });
    }
    if matches!(shape.operation.as_str(), "INSERT" | "UPDATE" | "DELETE") {
        facts.push(Fact {
            kind: "side_effect".into(),
            value: format!(
                "{} {}",
                shape.operation.to_ascii_lowercase(),
                if shape.tables.is_empty() {
                    "(table not known statically)".to_string()
                } else {
                    shape.tables.join(", ")
                }
            ),
            span: span.clone(),
            resolution,
            note: None,
        });
    }
    facts
}

/** A token-level fingerprint of a statement: words without literals, case and spacing ignored
 * Input
    - text: &str - statement
 * Output
    - String digest
*/
pub(crate) fn fingerprint(text: &str) -> String {
    let normalized = without_literals(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_uppercase();
    digest(
        "anchor/sql/v1",
        &[normalized.trim_end_matches(';').as_bytes()],
    )
}

/** The adapter for standalone .sql files
 * Fields
    - None
*/
pub(crate) struct Sql;

impl Adapter for Sql {
    /** The adapter's name
     * Input
        - None
     * Output
        - &'static str
    */
    fn name(&self) -> &'static str {
        "sql"
    }

    /** Report whether the file is a .sql file
     * Input
        - path: &str - path
     * Output
        - bool
    */
    fn supports(&self, path: &str) -> bool {
        path.to_ascii_lowercase().ends_with(".sql")
    }

    /** Split the file into statements at ';' outside literals and comments; a statement takes its
     * name from a preceding "-- name: X" comment (the sqlc and yesql convention), otherwise
     * "statement N"
     * Input
        - path: &str - path
        - text: &str - content
     * Output
        - Extraction
    */
    fn extract(&self, path: &str, text: &str) -> Extraction {
        let mut extraction = Extraction::default();
        let mut start = 0usize;
        let mut pending_name: Option<String> = None;
        let mut in_string = false;
        let mut number = 0;
        let bytes = text.as_bytes();
        let mut index = 0;
        let mut statement_start: Option<usize> = None;
        let line_of = |offset: usize| text[..offset].matches('\n').count() + 1;
        while index < bytes.len() {
            let byte = bytes[index];
            if !in_string && byte == b'-' && bytes.get(index + 1) == Some(&b'-') {
                let end = text[index..]
                    .find('\n')
                    .map_or(text.len(), |offset| index + offset);
                let comment = text[index + 2..end].trim();
                if let Some(name) = comment.strip_prefix("name:") {
                    pending_name = name.split_whitespace().next().map(str::to_string);
                }
                index = end;
                continue;
            }
            if byte == b'\'' {
                in_string = !in_string;
            }
            if !in_string && !byte.is_ascii_whitespace() && statement_start.is_none() {
                statement_start = Some(index);
            }
            if !in_string && byte == b';' {
                if let Some(begin) = statement_start.take() {
                    number += 1;
                    push_statement(
                        &mut extraction,
                        path,
                        text,
                        begin,
                        index + 1,
                        number,
                        pending_name.take(),
                        &line_of,
                    );
                }
                start = index + 1;
            }
            index += 1;
        }
        if let Some(begin) = statement_start {
            if !text[begin..].trim().is_empty() {
                number += 1;
                push_statement(
                    &mut extraction,
                    path,
                    text,
                    begin,
                    text.len(),
                    number,
                    pending_name.take(),
                    &line_of,
                );
            }
        }
        let _ = start;
        extraction
    }
}

/** Add one statement of a .sql file as a query entity
 * Input
    - extraction: &mut Extraction - output
    - path: &str - file
    - text: &str - file content
    - begin: usize - byte offset of the statement
    - end: usize - byte offset just past it
    - number: usize - 1-based statement number
    - name: Option<String> - name from a "-- name:" comment
    - line_of: &dyn Fn(usize) -> usize - line of a byte offset
 * Output
    - None
*/
#[allow(clippy::too_many_arguments)]
fn push_statement(
    extraction: &mut Extraction,
    path: &str,
    text: &str,
    begin: usize,
    end: usize,
    number: usize,
    name: Option<String>,
    line_of: &dyn Fn(usize) -> usize,
) {
    let statement = &text[begin..end];
    if !OPERATIONS.iter().any(|operation| {
        statement
            .trim_start()
            .to_ascii_uppercase()
            .starts_with(operation)
    }) {
        return;
    }
    let shape = shape(statement, false);
    let name = name.unwrap_or_else(|| format!("statement_{number}"));
    let span = Span {
        path: path.into(),
        start_line: line_of(begin),
        end_line: line_of(end.saturating_sub(1).max(begin)),
    };
    let fingerprint = fingerprint(statement);
    extraction.entities.push(Entity {
        language: language_of(path),
        kind: EntityKind::Query,
        path: path.into(),
        module: module_of(path),
        name: name.clone(),
        qualified: name.clone(),
        enclosing: None,
        overload: 0,
        signature: format!(
            "{} {}({})",
            shape.operation,
            shape.tables.join(", "),
            shape.parameters.join(", ")
        ),
        overloads: Vec::new(),
        start_line: span.start_line,
        end_line: span.end_line,
        start_byte: begin,
        end_byte: end,
        syntax_fingerprint: fingerprint.clone(),
        shape_fingerprint: fingerprint,
        source_digest: source_digest(statement),
        params: shape.parameters.clone(),
        facts: facts(&shape, &span),
        route: None,
        sql: Some(shape),
        analyzer: format!("sql/{ANALYZER_VERSION}"),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /** Check shapes, literal removal, dynamic uncertainty, and .sql statements
     * Input
        - None
     * Output
        - None (panics on failure)
    */
    #[test]
    fn analyzes_sql_shapes() {
        let found = shape(
            "SELECT t.id FROM tickets t JOIN sla_policies p ON p.id = t.policy_id WHERE t.status = 'OPEN' AND t.id = $1 AND t.age > 30",
            false,
        );
        assert_eq!(found.operation, "SELECT");
        assert_eq!(found.tables, vec!["tickets", "sla_policies"]);
        assert_eq!(found.parameters, vec!["$1"]);
        assert_eq!(found.dialect, "postgresql");
        assert!(!without_literals("WHERE a = 'OPEN' AND b > 30").contains("OPEN"));
        let dynamic = shape("SELECT * FROM __DYNAMIC__ WHERE id = ?", true);
        assert!(dynamic.tables.is_empty());
        assert!(dynamic.uncertainty.is_some());
        let file = Sql.extract(
            "db/q.sql",
            "-- name: GetTicket\nSELECT * FROM tickets WHERE id = $1;\n\nUPDATE tickets SET status = 'X' WHERE id = $1;\n",
        );
        assert_eq!(file.entities.len(), 2);
        assert_eq!(file.entities[0].qualified, "GetTicket");
        assert_eq!(file.entities[1].qualified, "statement_2");
        assert_eq!(
            (file.entities[1].start_line, file.entities[1].end_line),
            (4, 4)
        );
        assert!(file.entities[1]
            .facts
            .iter()
            .any(|fact| fact.kind == "side_effect"));
    }
}
