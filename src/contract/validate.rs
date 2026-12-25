// Validation: a contract that parses is not yet enforceable. Every symbol must resolve in the
// contract's scope at the evaluated revision, with the right number of arguments; every argument
// must be a declared key; the ordering must be possible; durations need units; rule IDs are unique
// across the repository; two contracts on one flow must not disagree about the same rule; and every
// required test must exist in the registered adapter's path. Errors make a contract unenforceable;
// warnings do not.

use std::collections::{BTreeMap, BTreeSet};

use super::model::{Assertion, Call, Contract, Diagnostic, Method, Stage};
use super::structural::Definition;
use crate::platform::glob;

/** The repository facts validation needs
 * Fields
    - flows: BTreeSet<String> - flows declared in .crane/governance.yaml
    - files: Vec<String> - every repository path of the snapshot
    - definitions: BTreeMap<String, Vec<Definition>> - functions defined in the contract's scope
    - tests: BTreeSet<String> - test names found in the adapter's path
*/
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    pub(crate) flows: BTreeSet<String>,
    pub(crate) files: Vec<String>,
    pub(crate) definitions: BTreeMap<String, Vec<Definition>>,
    pub(crate) tests: BTreeSet<String>,
}

/** Find the test names of node:test (or jest-style) files: test("NAME", ...) and it("NAME", ...)
 * Input
    - text: &str - a test file
 * Output
    - Vec<String>
*/
pub(crate) fn test_names(text: &str) -> Vec<String> {
    let tokens = crate::anchor::extract::lexer::tokenize(text);
    let mut names = Vec::new();
    for window in tokens.windows(3) {
        if matches!(window[0].text.as_str(), "test" | "it")
            && window[1].text == "("
            && window[2].kind == crate::anchor::extract::lexer::Kind::Str
        {
            if let Some(name) = window[2].literal() {
                names.push(name.to_string());
            }
        }
    }
    names
}

/** Validate contracts
 * Input
    - contracts: &[Contract] - the contracts being validated
    - others: &[Contract] - the other active contracts of the repository (for conflicts)
    - facts: &dyn Fn(&Contract) -> Facts - the repository facts for a contract's scope
 * Output
    - Vec<Diagnostic> in line order
*/
pub(crate) fn validate(
    contracts: &[Contract],
    others: &[Contract],
    facts: &dyn Fn(&Contract) -> Facts,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut names = BTreeSet::new();
    let mut rule_ids: BTreeMap<String, String> = BTreeMap::new();
    for other in others {
        if contracts.iter().any(|contract| contract.name == other.name) {
            continue;
        }
        for rule in &other.rules {
            rule_ids.insert(rule.id.clone(), other.name.clone());
        }
    }
    for contract in contracts {
        if !names.insert(contract.name.clone()) {
            out.push(Diagnostic::error(
                "DUPLICATE_CONTRACT",
                contract.line,
                1,
                format!("contract {} is defined twice", contract.name),
                "rename one; contract names are stable IDs",
            ));
        }
        let facts = facts(contract);
        one(contract, &facts, &mut rule_ids, &mut out);
        conflicts(contract, others, &mut out);
    }
    out.sort_by(|left, right| {
        (left.line, left.column, &left.code).cmp(&(right.line, right.column, &right.code))
    });
    out
}

/** Check a call's arguments are declared keys or '_'
 * Input
    - call: &Call - call shape
    - keys: &[String] - declared keys
    - line: usize - line
    - out: &mut Vec<Diagnostic> - findings
 * Output
    - None
*/
fn keys_of(call: &Call, keys: &[String], line: usize, out: &mut Vec<Diagnostic>) {
    for arg in &call.args {
        if arg != "_" && !keys.contains(arg) {
            out.push(Diagnostic::error("UNKNOWN_KEY", line, 0, format!("{}(...) uses '{arg}', which is not a declared key", call.name), format!("declare it (key {arg};) or write '_' for an argument that does not identify the subject")));
        }
    }
}

/** Check a symbol resolves in scope with the right number of arguments
 * Input
    - call: &Call - call shape
    - facts: &Facts - repository facts
    - line: usize - line
    - missing: &str - severity when it is missing ("error" or "warning")
    - out: &mut Vec<Diagnostic> - findings
 * Output
    - None
*/
fn resolves(call: &Call, facts: &Facts, line: usize, missing: &str, out: &mut Vec<Diagnostic>) {
    match facts.definitions.get(&call.name) {
        None => {
            let message = format!(
                "{} is not defined in the contract's scope at this revision",
                call.name
            );
            let hint = "check the name, or widen the scope to the file that defines it";
            out.push(if missing == "error" {
                Diagnostic::error("ENDPOINT_MISSING", line, 0, message, hint)
            } else {
                Diagnostic::warning("ENDPOINT_MISSING", line, message, hint)
            });
        }
        Some(definitions) => {
            if definitions.len() > 1 {
                let places = definitions
                    .iter()
                    .map(|definition| format!("{}:{}", definition.file, definition.line))
                    .collect::<Vec<_>>();
                out.push(Diagnostic::warning("AMBIGUOUS_SYMBOL", line, format!("{} is defined {} times ({})", call.name, definitions.len(), places.join(", ")), "narrow the scope so one definition remains; calls to it are coverage gaps until then"));
            }
            let params = definitions[0].params;
            if params != call.args.len() {
                out.push(Diagnostic::error(
                    "TYPE_MISMATCH",
                    line,
                    0,
                    format!(
                        "{} takes {params} argument(s) at {}:{}, but the contract binds {}",
                        call.name,
                        definitions[0].file,
                        definitions[0].line,
                        call.args.len()
                    ),
                    "bind one key or '_' per parameter, in order",
                ));
            }
        }
    }
}

/** Validate one contract
 * Input
    - contract: &Contract - contract
    - facts: &Facts - repository facts
    - rule_ids: &mut BTreeMap<String, String> - rule IDs seen, to their contract
    - out: &mut Vec<Diagnostic> - findings
 * Output
    - None
*/
fn one(
    contract: &Contract,
    facts: &Facts,
    rule_ids: &mut BTreeMap<String, String>,
    out: &mut Vec<Diagnostic>,
) {
    let line = contract.line;
    if !contract.flow.is_empty() && !facts.flows.contains(&contract.flow) {
        out.push(Diagnostic::error(
            "FLOW_UNKNOWN",
            line,
            0,
            format!("{} is not a flow of .crane/governance.yaml", contract.flow),
            "trace and approve the flow first ('crane flow trace --from SYMBOL --flow ID')",
        ));
    }
    if contract.scope.is_empty() {
        out.push(Diagnostic::error(
            "SCOPE_MISSING",
            line,
            0,
            "the contract has no scope",
            "add scope \"src/area/**\"; the analysis reads only files in scope",
        ));
    } else if !facts.files.iter().any(|file| {
        contract
            .scope
            .iter()
            .any(|pattern| glob::matches(pattern, file))
    }) {
        out.push(Diagnostic::error(
            "SCOPE_EMPTY",
            line,
            0,
            format!("no file matches the scope {}", contract.scope.join(", ")),
            "fix the globs; they are relative to the repository root",
        ));
    }
    let mut keys = BTreeSet::new();
    if contract.keys.is_empty() {
        out.push(Diagnostic::error(
            "KEYS_MISSING",
            line,
            0,
            "the contract declares no subject key",
            "declare what identifies the subject, such as key ticket.id, requested_level;",
        ));
    }
    for key in &contract.keys {
        if !keys.insert(key) {
            out.push(Diagnostic::error(
                "DUPLICATE_KEY",
                line,
                0,
                format!("key {key} is declared twice"),
                "declare each key once",
            ));
        }
    }
    if contract.protect.name.is_empty() {
        out.push(Diagnostic::error(
            "PROTECT_MISSING",
            line,
            0,
            "the contract protects no operation",
            "add protect OPERATION(KEY, ...);",
        ));
    } else {
        keys_of(&contract.protect, &contract.keys, line, out);
        resolves(&contract.protect, facts, line, "error", out);
        for key in &contract.keys {
            if !contract.protect.args.contains(key) {
                out.push(Diagnostic::warning(
                    "KEY_UNBOUND",
                    line,
                    format!(
                        "key {key} is not bound to an argument of {}",
                        contract.protect.name
                    ),
                    "bind it in protect, or remove it",
                ));
            }
        }
    }
    for call in &contract.invalidate {
        keys_of(call, &contract.keys, line, out);
        resolves(call, facts, line, "warning", out);
    }
    match &contract.tests {
        Some(tests) if tests.adapter != "node" => out.push(Diagnostic::error(
            "ADAPTER_UNKNOWN",
            line,
            0,
            format!("'{}' is not a registered test adapter", tests.adapter),
            "use tests node \"PATH\" (node --test); only registered adapters run",
        )),
        _ => {}
    }
    if contract.gate == Stage::Runtime {
        out.push(Diagnostic::warning("RUNTIME_DETECT_ONLY", line, "no trusted runtime mediator is configured, so runtime results are detected, not prevented", "use gate merge to block changes before they land"));
    }
    let mut elapsed: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut local = BTreeSet::new();
    for rule in &contract.rules {
        let line = rule.line;
        if !local.insert(rule.id.clone()) {
            out.push(Diagnostic::error(
                "DUPLICATE_RULE_ID",
                line,
                0,
                format!("rule {} appears twice in {}", rule.id, contract.name),
                "rule IDs are stable; give each rule its own",
            ));
        } else if let Some(owner) = rule_ids
            .get(&rule.id)
            .filter(|owner| **owner != contract.name)
        {
            out.push(Diagnostic::error(
                "DUPLICATE_RULE_ID",
                line,
                0,
                format!("rule {} is already used by contract {owner}", rule.id),
                "rule IDs are unique in the repository",
            ));
        }
        rule_ids.insert(rule.id.clone(), contract.name.clone());
        for method in &rule.evidence {
            if !rule.assertion.supported().contains(method) {
                let supported = rule
                    .assertion
                    .supported()
                    .iter()
                    .map(|method| method.word())
                    .collect::<Vec<_>>();
                out.push(Diagnostic::error(
                    "UNSUPPORTED_METHOD",
                    line,
                    0,
                    format!(
                        "rule {} cannot be established by {} evidence",
                        rule.id,
                        method.word()
                    ),
                    format!("use {}", supported.join(" or ")),
                ));
            }
        }
        if rule.evidence.contains(&Method::Trace) && contract.tests.is_none() {
            out.push(Diagnostic::error("TRACE_SOURCE_MISSING", line, 0, format!("rule {} needs trace evidence, but the contract registers no test adapter to record it", rule.id), "add tests node \"PATH\"; only traces of the registered adapter's isolated runs are authorized"));
        }
        match &rule.assertion {
            Assertion::RequiredCheck { before, check, .. } => {
                if *before != contract.protect.name {
                    out.push(Diagnostic::error("IMPOSSIBLE_ORDERING", line, 0, format!("rule {} orders a check before {before}, which is not the protected operation {}", rule.id, contract.protect.name), format!("write before {}", contract.protect.name)));
                }
                if check.name == contract.protect.name {
                    out.push(Diagnostic::error("IMPOSSIBLE_ORDERING", line, 0, format!("rule {} requires {} before itself", rule.id, check.name), "require a check, not the operation"));
                }
                keys_of(check, &contract.keys, line, out);
                resolves(check, facts, line, "error", out);
                if check.args.iter().all(|arg| arg == "_") {
                    out.push(Diagnostic::error("CORRELATION_MISSING", line, 0, format!("{}(...) binds no key, so it cannot be tied to the subject of {}", check.name, contract.protect.name), "bind at least one argument to a key, such as ticket.id"));
                }
                for arg in check.args.iter().filter(|arg| *arg != "_") {
                    if !contract.protect.args.contains(arg) {
                        out.push(Diagnostic::error("CORRELATION_MISSING", line, 0, format!("{}(...) binds {arg}, which {} does not take", check.name, contract.protect.name), "correlate checks through keys the protected operation is called with"));
                    }
                }
            }
            Assertion::Forbid { target, from } => {
                if *target != contract.protect.name {
                    out.push(Diagnostic::error("ENDPOINT_MISSING", line, 0, format!("rule {} forbids {target}, which is not the protected operation", rule.id), format!("write forbid {} from \"...\"", contract.protect.name)));
                }
                if !facts.files.iter().any(|file| glob::matches(from, file)) {
                    out.push(Diagnostic::warning("SCOPE_EMPTY", line, format!("no file matches {from} yet; the rule is not applicable until one does"), "check the glob"));
                }
            }
            Assertion::Once { target, per } => {
                if *target != contract.protect.name {
                    out.push(Diagnostic::error("ENDPOINT_MISSING", line, 0, format!("rule {} limits {target}, which is not the protected operation", rule.id), format!("write once {} per ...", contract.protect.name)));
                }
                for key in per {
                    if !contract.keys.contains(key) {
                        out.push(Diagnostic::error("UNKNOWN_KEY", line, 0, format!("'{key}' is not a declared key"), "declare it with key"));
                    }
                }
            }
            Assertion::Elapsed { from, to, millis, .. } => {
                if from == to {
                    out.push(Diagnostic::error("IMPOSSIBLE_ORDERING", line, 0, format!("rule {} measures time from {from} to itself", rule.id), "measure from the event that starts the clock, such as the creation"));
                }
                if *to != contract.protect.name {
                    out.push(Diagnostic::error("ENDPOINT_MISSING", line, 0, format!("rule {} ends at {to}, which is not the protected operation", rule.id), format!("write ... to {}", contract.protect.name)));
                }
                if !facts.definitions.contains_key(from) {
                    out.push(Diagnostic::warning("ENDPOINT_MISSING", line, format!("{from} is not defined in scope; its events may still be recorded"), "check the event name"));
                }
                if let Some(other) = elapsed.insert((from.clone(), to.clone()), *millis) {
                    if other != *millis {
                        out.push(Diagnostic::error("CONFLICTING_POLICY", line, 0, format!("two rules give different durations from {from} to {to}"), "keep one duration"));
                    }
                }
            }
            Assertion::Preserve { .. } => {}
            Assertion::RequireTest { name } => match &contract.tests {
                None => out.push(Diagnostic::error("TESTS_MISSING", line, 0, format!("rule {} requires test \"{name}\", but the contract registers no test adapter", rule.id), "add tests node \"PATH\"")),
                Some(tests) if !facts.tests.contains(name) => out.push(Diagnostic::error("TEST_MISSING", line, 0, format!("no test named \"{name}\" exists in {}", tests.path), "write the test first, or fix the name")),
                Some(_) => {}
            },
            Assertion::Approval { role } => {
                if role != "owner" {
                    out.push(Diagnostic::error("UNSUPPORTED_ROLE", line, 0, format!("approval by '{role}' is not supported"), "use approval owner (a sign-off signed with an admin key)"));
                }
                if contract.owner.is_empty() {
                    out.push(Diagnostic::error("OWNER_MISSING", line, 0, "approval owner needs an owner", "add owner \"TEAM\";"));
                }
            }
        }
    }
}

/** Find conflicts with other active contracts of the same flow: the same assertion with a different
 * severity, so one would loosen what the other requires
 * Input
    - contract: &Contract - contract
    - others: &[Contract] - other active contracts
    - out: &mut Vec<Diagnostic> - findings
 * Output
    - None
*/
fn conflicts(contract: &Contract, others: &[Contract], out: &mut Vec<Diagnostic>) {
    for other in others
        .iter()
        .filter(|other| other.name != contract.name && other.flow == contract.flow)
    {
        for rule in &contract.rules {
            for theirs in &other.rules {
                if theirs.assertion == rule.assertion && theirs.severity != rule.severity {
                    out.push(Diagnostic::error("CONFLICTING_POLICY", rule.line, 0, format!("rule {} is {} here but {} as {} in contract {}", rule.id, word(rule.severity), word(theirs.severity), theirs.id, other.name), "use one severity for the same property; the stricter one applies until then"));
                }
            }
        }
    }
}

/** The AgentScript word of a severity
 * Input
    - severity: Severity - severity
 * Output
    - &'static str
*/
fn word(severity: super::model::Severity) -> &'static str {
    match severity {
        super::model::Severity::Blocking => "blocking",
        super::model::Severity::Advisory => "advisory",
    }
}
