// Unit tests of flow contracts: the grammar and formatter, validation, the structural analyzer on
// the synthetic ticket service and each change it must catch, the behavioral evaluator under a
// controlled clock, concurrency, duplicates, late and missing events, and the TAP reader.

use super::adapter::{is_test_file, test_files};
use super::behavior;
use super::evaluate::spec;
use super::model::{Assertion, Contract, Outcome};
use super::structural::{self, analyze, Analysis};
use super::syntax::{format, parse};
use super::validate::{self, Facts};

/** The fixture contract */
const CONTRACT: &str = include_str!("../../tests/fixtures/contracts/escalation.contract");

/** The fixture's source files, by repository path */
const BASE: &[(&str, &str)] = &[
    (
        "src/tickets/checks.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/checks.js"),
    ),
    (
        "src/tickets/clock.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/clock.js"),
    ),
    (
        "src/tickets/escalation.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/escalation.js"),
    ),
    (
        "src/tickets/handlers.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/handlers.js"),
    ),
    (
        "src/tickets/policy.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/policy.js"),
    ),
    (
        "src/tickets/routes.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/routes.js"),
    ),
    (
        "src/tickets/store.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/store.js"),
    ),
    (
        "src/tickets/trace.js",
        include_str!("../../tests/fixtures/contracts/tickets/src/tickets/trace.js"),
    ),
];

/** The compiled fixture contract
 * Input
    - None
 * Output
    - Contract
*/
fn contract() -> Contract {
    let parsed = parse(CONTRACT);
    assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
    parsed.contracts[0].clone()
}

/** The base files with some replaced
 * Input
    - overlay: &[(&str, &str)] - replaced files
 * Output
    - Vec<(String, String)>
*/
fn files(overlay: &[(&str, &str)]) -> Vec<(String, String)> {
    BASE.iter()
        .map(|(path, text)| {
            let text = overlay
                .iter()
                .find(|(other, _)| other == path)
                .map_or(*text, |(_, text)| *text);
            ((*path).to_string(), text.to_string())
        })
        .collect()
}

/** Analyze files with the fixture contract
 * Input
    - overlay: &[(&str, &str)] - replaced files
 * Output
    - Analysis
*/
fn analysis(overlay: &[(&str, &str)]) -> Analysis {
    analyze(&files(overlay), &spec(&contract()))
}

/** The rules a required-check analysis finds violated, by rule ID
 * Input
    - analysis: &Analysis - analysis
 * Output
    - Vec<String>
*/
fn violated(analysis: &Analysis) -> Vec<String> {
    let contract = contract();
    let mut out = Vec::new();
    for rule in &contract.rules {
        let Assertion::RequiredCheck { check, expect, .. } = &rule.assertion else {
            continue;
        };
        for arrival in &analysis.arrivals {
            let bound = structural::bindings(&contract.protect.args, arrival);
            let holds =
                arrival.facts.iter().any(|fact| {
                    fact.name == check.name
                        && fact.value == *expect
                        && check.args.iter().enumerate().all(|(index, arg)| {
                            arg == "_" || bound.get(arg) == fact.args.get(index)
                        })
                });
            if !holds {
                out.push(rule.id.clone());
                break;
            }
        }
    }
    out
}

/** A draft formats canonically, formatting is idempotent, and it parses back to the same contract
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn formats_and_round_trips() {
    let contract = contract();
    let text = format(std::slice::from_ref(&contract));
    let again = parse(&text);
    assert!(again.diagnostics.is_empty(), "{:#?}", again.diagnostics);
    assert_eq!(
        serde_json::to_value(&again.contracts[0]).unwrap(),
        serde_json::to_value(&contract).unwrap()
    );
    assert_eq!(format(&again.contracts), text, "formatting is idempotent");
    assert_eq!(contract.rules.len(), 10);
    assert_eq!(contract.rules[1].evidence.len(), 2);
}

/** Comparisons, arithmetic, quantifiers and missing units are refused with stable codes and hints
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn explains_unsupported_conditions() {
    let cases = [
        (
            "rule R-1 before op require ownership.allowed == true;",
            "UNSUPPORTED_EXPRESSION",
        ),
        (
            "rule R-1 before op require check(k) > 3;",
            "UNSUPPORTED_EXPRESSION",
        ),
        (
            "rule R-1 forall tickets require check(k);",
            "UNSUPPORTED_QUANTIFIER",
        ),
        ("rule R-1 elapsed 240 from a to op;", "UNITS_MISSING"),
        ("rule R-1 elapsed 4w from a to op;", "UNITS_INCONSISTENT"),
        (
            "rule R-1 before op require check(k + 1) == true;",
            "UNSUPPORTED_EXPRESSION",
        ),
    ];
    for (rule, code) in cases {
        let text = format!("contract C on flow F {{\n  key k;\n  protect op(k);\n  {rule}\n}}\n");
        let parsed = parse(&text);
        assert!(
            parsed
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == code && diagnostic.line == 4),
            "{rule}: {:#?}",
            parsed.diagnostics
        );
    }
}

/** Validation reports unknown flows, missing endpoints, duplicate IDs and impossible ordering
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn validation_separates_syntax_from_enforceability() {
    let text = "contract C on flow Missing {\n  scope \"src/**\";\n  key ticket.id;\n  protect unlockLevel(ticket.id);\n  rule A-1 before unlockLevel require nothing(ticket.id) == true;\n  rule A-1 before slaElapsed require slaElapsed(other) == true;\n  rule A-2 elapsed 5m from unlockLevel to unlockLevel;\n  rule A-3 require_test \"absent\";\n}\n";
    let parsed = parse(text);
    assert!(
        parsed.diagnostics.is_empty(),
        "syntactically valid: {:#?}",
        parsed.diagnostics
    );
    let facts = Facts {
        flows: ["TicketEscalation".to_string()].into_iter().collect(),
        files: BASE.iter().map(|(path, _)| (*path).to_string()).collect(),
        definitions: structural::index(&files(&[])),
        tests: Default::default(),
    };
    let diagnostics = validate::validate(&parsed.contracts, &[], &|_| facts.clone());
    let codes = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect::<Vec<_>>();
    for code in [
        "FLOW_UNKNOWN",
        "TYPE_MISMATCH",
        "ENDPOINT_MISSING",
        "DUPLICATE_RULE_ID",
        "IMPOSSIBLE_ORDERING",
        "UNKNOWN_KEY",
        "TESTS_MISSING",
    ] {
        assert!(codes.contains(&code), "{code} missing from {codes:?}");
    }
}

/** Two contracts on one Flow that disagree are refused as CONFLICTING_POLICY
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn conflicting_policies_are_refused() {
    let mine = parse("contract A on flow F {\n  key k;\n  protect op(k);\n  rule X-1 before op require c(k) == true advisory;\n}\n").contracts;
    let theirs = parse("contract B on flow F {\n  key k;\n  protect op(k);\n  rule Y-1 before op require c(k) == true blocking;\n}\n").contracts;
    let diagnostics = validate::validate(&mine, &theirs, &|_| Facts::default());
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "CONFLICTING_POLICY"),
        "{diagnostics:#?}"
    );
}

/** The valid service satisfies every required check on every modeled path
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn valid_code_satisfies_every_required_check() {
    let analysis = analysis(&[]);
    assert!(analysis.gaps.is_empty(), "{:#?}", analysis.gaps);
    assert_eq!(
        analysis.arrivals.len(),
        1,
        "one modeled path: the escalate route"
    );
    assert!(
        violated(&analysis).is_empty(),
        "{:#?}",
        analysis.arrivals[0].facts
    );
    assert!(
        analysis.writes.is_empty(),
        "createdAt is never assigned after creation"
    );
}

/** MER-184: the fast-track route reaches the write without the SLA check, with a witness
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn alternate_route_omits_the_sla_check() {
    let analysis = analysis(&[
        (
            "src/tickets/handlers.js",
            include_str!(
                "../../tests/fixtures/contracts/variants/alternate-route/src/tickets/handlers.js"
            ),
        ),
        (
            "src/tickets/routes.js",
            include_str!(
                "../../tests/fixtures/contracts/variants/alternate-route/src/tickets/routes.js"
            ),
        ),
    ]);
    assert_eq!(analysis.arrivals.len(), 2);
    assert_eq!(violated(&analysis), vec!["ESC-02".to_string()]);
    let witness = analysis
        .arrivals
        .iter()
        .find(|arrival| {
            arrival
                .path
                .iter()
                .any(|step| step.symbol == "fastTrackEscalation")
        })
        .unwrap();
    let last = witness.path.last().unwrap();
    assert_eq!(
        (last.file.as_str(), last.note.as_str()),
        (
            "src/tickets/handlers.js",
            "calls unlockLevel(ticketId, level)"
        )
    );
}

/** The bypass branch, the ignored result, the mismatched ticket and the wrong level each fail
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn each_bypass_fails() {
    for (name, text, rule) in [
        (
            "bypass-branch",
            include_str!(
                "../../tests/fixtures/contracts/variants/bypass-branch/src/tickets/handlers.js"
            ),
            "ESC-02",
        ),
        (
            "ignored-result",
            include_str!(
                "../../tests/fixtures/contracts/variants/ignored-result/src/tickets/handlers.js"
            ),
            "ESC-02",
        ),
        (
            "mismatched-ticket",
            include_str!(
                "../../tests/fixtures/contracts/variants/mismatched-ticket/src/tickets/handlers.js"
            ),
            "ESC-02",
        ),
        (
            "wrong-level",
            include_str!(
                "../../tests/fixtures/contracts/variants/wrong-level/src/tickets/handlers.js"
            ),
            "ESC-04",
        ),
    ] {
        let analysis = analysis(&[("src/tickets/handlers.js", text)]);
        assert!(
            violated(&analysis).contains(&rule.to_string()),
            "{name}: {:?}",
            violated(&analysis)
        );
    }
}

/** A computed lookup that may reach the write is a DYNAMIC_DISPATCH gap
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn dynamic_dispatch_is_a_gap_not_a_pass() {
    let analysis = analysis(&[
        (
            "src/tickets/handlers.js",
            include_str!(
                "../../tests/fixtures/contracts/variants/dynamic-dispatch/src/tickets/handlers.js"
            ),
        ),
        (
            "src/tickets/routes.js",
            include_str!(
                "../../tests/fixtures/contracts/variants/dynamic-dispatch/src/tickets/routes.js"
            ),
        ),
    ]);
    assert!(
        analysis
            .gaps
            .iter()
            .any(|gap| gap.code == "DYNAMIC_DISPATCH"),
        "{:#?}",
        analysis.gaps
    );
    let gap = analysis
        .gaps
        .iter()
        .find(|gap| gap.code == "DYNAMIC_DISPATCH")
        .unwrap();
    assert!(
        gap.evidence.contains("trace"),
        "the gap names the evidence that would settle it"
    );
}

/** Checks through helpers, renamed imports, aliases and branches are recognized
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn guards_through_helpers_aliases_and_branches() {
    let handlers = r#"
const { ownsTicket, isUnresolved, slaElapsed: sla, isNextLevel } = require("./checks");
const { unlockLevel } = require("./escalation");
function ensureEligible(ticketId) {
  if (!sla(ticketId)) throw new Error("sla");
}
function requestEscalation(caller, ticketId, level) {
  const id = ticketId;
  if (!ownsTicket(id, caller) || !isUnresolved(id)) {
    return { ok: false };
  }
  try {
    ensureEligible(id);
  } catch (error) {
    return { ok: false };
  }
  const ok = isNextLevel(id, level) === true;
  if (ok && level > 0) {
    return unlockLevel(ticketId, level);
  }
  return { ok: false };
}
"#;
    let analysis = analysis(&[("src/tickets/handlers.js", handlers)]);
    assert!(analysis.gaps.is_empty(), "{:#?}", analysis.gaps);
    assert!(!analysis.arrivals.is_empty());
    // 'ok' is bound to a comparison, not to the check's result, so ESC-04 is not proven
    assert_eq!(
        violated(&analysis),
        vec!["ESC-04".to_string()],
        "{:#?}",
        analysis.arrivals
    );
}

/** A state change after a check cancels it for the same subject
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_state_change_invalidates_a_check() {
    let handlers = r#"
const { ownsTicket, isUnresolved, slaElapsed, isNextLevel } = require("./checks");
const { unlockLevel } = require("./escalation");
const { updateTicket } = require("./store");
function requestEscalation(caller, ticketId, level) {
  if (!ownsTicket(ticketId, caller)) return null;
  if (!isUnresolved(ticketId)) return null;
  if (!slaElapsed(ticketId)) return null;
  if (!isNextLevel(ticketId, level)) return null;
  updateTicket(ticketId, { note: "escalating" });
  return unlockLevel(ticketId, level);
}
"#;
    let analysis = analysis(&[("src/tickets/handlers.js", handlers)]);
    let mut rules = violated(&analysis);
    rules.sort();
    assert_eq!(rules, vec!["ESC-01", "ESC-02", "ESC-03", "ESC-04"]);
}

/** A loop that reaches the write is a gap
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn loops_reaching_the_operation_are_gaps() {
    let handlers = r#"
const { unlockLevel } = require("./escalation");
function unlockAll(ticketIds, level) {
  for (const id of ticketIds) {
    unlockLevel(id, level);
  }
}
"#;
    let analysis = analysis(&[("src/tickets/handlers.js", handlers)]);
    assert!(
        analysis
            .gaps
            .iter()
            .any(|gap| gap.code == "LOOP_REACHES_OPERATION"),
        "{:#?}",
        analysis.gaps
    );
}

/** A write to a preserved field after creation is found
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn preserved_field_writes_are_found() {
    let store = include_str!("../../tests/fixtures/contracts/tickets/src/tickets/store.js").replace("Object.assign(ticket, allowed, { updatedAt: clock.now() });", "Object.assign(ticket, allowed, { updatedAt: clock.now() });\n  ticket.createdAt = clock.now();");
    let analysis = analysis(&[("src/tickets/store.js", &store)]);
    assert_eq!(analysis.writes.len(), 1);
    assert_eq!(analysis.writes[0].step.file, "src/tickets/store.js");
}

/** Build a JSON Lines event
 * Input
    - id: &str - event ID
    - run: &str - run
    - seq: u64 - sequence
    - at: u64 - time
    - kind: &str - kind
    - name: &str - emitter
    - subject: serde_json::Value - subject
    - result: Option<bool> - check result
 * Output
    - String
*/
#[allow(clippy::too_many_arguments)]
fn event(
    id: &str,
    run: &str,
    seq: u64,
    at: u64,
    kind: &str,
    name: &str,
    subject: serde_json::Value,
    result: Option<bool>,
) -> String {
    let mut value = serde_json::json!({"event_id": id, "tenant": "t", "run": run, "seq": seq, "at": at, "kind": kind, "name": name, "subject": subject});
    if let Some(result) = result {
        value["result"] = serde_json::json!(result);
    }
    value.to_string()
}

/** The behavioral outcome of a rule over JSON Lines
 * Input
    - rule: &str - rule ID
    - lines: &[String] - events
 * Output
    - behavior::Finding
*/
fn observe(rule: &str, lines: &[String]) -> behavior::Finding {
    let contract = contract();
    let rule = contract
        .rules
        .iter()
        .find(|candidate| candidate.id == rule)
        .unwrap();
    behavior::evaluate(
        &contract,
        &rule.assertion,
        &behavior::parse(&lines.join("\n")),
    )
}

/** The SLA rule on a controlled clock: before, at and after the boundary
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn controlled_clock_boundary() {
    let sla = 240 * 60_000;
    let ticket = serde_json::json!({"ticket.id": "T-1"});
    let unlock = serde_json::json!({"ticket.id": "T-1", "requested_level": 1});
    for (offset, expected) in [
        (sla - 1, Outcome::Violation),
        (sla, Outcome::Satisfied),
        (sla + 1, Outcome::Satisfied),
    ] {
        let lines = vec![
            event(
                "1",
                "r",
                1,
                0,
                "created",
                "createTicket",
                ticket.clone(),
                None,
            ),
            event(
                "2",
                "r",
                2,
                offset,
                "unlock",
                "unlockLevel",
                unlock.clone(),
                None,
            ),
            event(
                "3",
                "r",
                3,
                offset,
                "run_end",
                "run_end",
                serde_json::json!({}),
                None,
            ),
        ];
        assert_eq!(
            observe("ESC-05", &lines).outcome,
            expected,
            "unlock {offset} ms after creation"
        );
    }
}

/** Trace checks correlate by subject and run; evidence never leaks between them
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn checks_correlate_by_subject_and_run() {
    let unlock = |ticket: &str| serde_json::json!({"ticket.id": ticket, "requested_level": 1});
    let check = |ticket: &str| serde_json::json!({"ticket.id": ticket});
    // T-6's check never satisfies T-7's unlock, and run a's check never satisfies run b
    let lines = vec![
        event(
            "1",
            "a",
            1,
            0,
            "check",
            "slaElapsed",
            check("T-6"),
            Some(true),
        ),
        event("2", "a", 2, 0, "unlock", "unlockLevel", unlock("T-7"), None),
        event(
            "3",
            "a",
            3,
            0,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
        event("1", "b", 1, 0, "unlock", "unlockLevel", unlock("T-6"), None),
        event(
            "2",
            "b",
            2,
            0,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
    ];
    let finding = observe("ESC-02", &lines);
    assert_eq!(finding.outcome, Outcome::Violation);
    assert!(
        finding.message.contains("(and 1 more)"),
        "{}",
        finding.message
    );
}

/** A denied check does not qualify, and a state change invalidates an earlier check
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn denied_checks_and_state_changes_do_not_qualify() {
    let unlock = serde_json::json!({"ticket.id": "T-1", "requested_level": 1});
    let ticket = serde_json::json!({"ticket.id": "T-1"});
    let denied = vec![
        event(
            "1",
            "r",
            1,
            0,
            "check",
            "slaElapsed",
            ticket.clone(),
            Some(true),
        ),
        event(
            "2",
            "r",
            2,
            0,
            "check",
            "slaElapsed",
            ticket.clone(),
            Some(false),
        ),
        event(
            "3",
            "r",
            3,
            0,
            "unlock",
            "unlockLevel",
            unlock.clone(),
            None,
        ),
        event(
            "4",
            "r",
            4,
            0,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
    ];
    assert_eq!(observe("ESC-02", &denied).outcome, Outcome::Violation);
    let changed = vec![
        event(
            "1",
            "r",
            1,
            0,
            "check",
            "slaElapsed",
            ticket.clone(),
            Some(true),
        ),
        event(
            "2",
            "r",
            2,
            0,
            "resolve",
            "resolveTicket",
            ticket.clone(),
            None,
        ),
        event("3", "r", 3, 0, "unlock", "unlockLevel", unlock, None),
        event(
            "4",
            "r",
            4,
            0,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
    ];
    let finding = observe("ESC-02", &changed);
    assert_eq!(finding.outcome, Outcome::Violation);
    assert!(
        finding.message.contains("resolveTicket"),
        "{}",
        finding.message
    );
}

/** Duplicate, late, out-of-order events and missing terminals are reported, never passed
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn duplicates_late_events_and_missing_terminals() {
    let unlock = serde_json::json!({"ticket.id": "T-1", "requested_level": 1});
    let ticket = serde_json::json!({"ticket.id": "T-1"});
    // Out of order and duplicated: counted once, ordered by sequence
    let lines = vec![
        event(
            "2",
            "r",
            2,
            5,
            "unlock",
            "unlockLevel",
            unlock.clone(),
            None,
        ),
        event(
            "1",
            "r",
            1,
            1,
            "check",
            "slaElapsed",
            ticket.clone(),
            Some(true),
        ),
        event(
            "1",
            "r",
            1,
            1,
            "check",
            "slaElapsed",
            ticket.clone(),
            Some(true),
        ),
        event(
            "3",
            "r",
            3,
            9,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
        event(
            "4",
            "r",
            4,
            12,
            "check",
            "slaElapsed",
            ticket.clone(),
            Some(true),
        ),
    ];
    let finding = observe("ESC-02", &lines);
    assert_eq!(finding.outcome, Outcome::Satisfied, "{finding:#?}");
    assert!(finding
        .limitations
        .iter()
        .any(|line| line.contains("duplicate")));
    assert!(finding.limitations.iter().any(|line| line.contains("late")));
    assert!(finding
        .limitations
        .iter()
        .any(|line| line.contains("out of order")));
    // Without a terminal event the window is incomplete: never a pass
    let open = vec![
        event(
            "1",
            "r",
            1,
            1,
            "check",
            "slaElapsed",
            ticket.clone(),
            Some(true),
        ),
        event(
            "2",
            "r",
            2,
            5,
            "unlock",
            "unlockLevel",
            unlock.clone(),
            None,
        ),
    ];
    assert_eq!(observe("ESC-02", &open).outcome, Outcome::Unresolved);
    // A duplicate unlock is a violation of once-per-level, but a repeated delivery of one event is not
    let twice = vec![
        event(
            "1",
            "r",
            1,
            1,
            "unlock",
            "unlockLevel",
            unlock.clone(),
            None,
        ),
        event(
            "1",
            "r",
            1,
            1,
            "unlock",
            "unlockLevel",
            unlock.clone(),
            None,
        ),
        event(
            "2",
            "r",
            2,
            2,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
    ];
    assert_eq!(observe("ESC-07", &twice).outcome, Outcome::Satisfied);
    let applied_twice = vec![
        event(
            "1",
            "r",
            1,
            1,
            "unlock",
            "unlockLevel",
            unlock.clone(),
            None,
        ),
        event("2", "r", 2, 2, "unlock", "unlockLevel", unlock, None),
        event(
            "3",
            "r",
            3,
            3,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
    ];
    assert_eq!(
        observe("ESC-07", &applied_twice).outcome,
        Outcome::Violation
    );
}

/** An update never resets the creation clock
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn an_update_never_resets_the_clock() {
    let ticket = |created: u64| {
        serde_json::json!({"event_id": format!("e{created}"), "tenant": "t", "run": "r", "seq": created, "at": created, "kind": "update", "name": "updateTicket", "subject": {"ticket.id": "T-2"}, "values": {"createdAt": if created == 1 { 0 } else { 500 }}}).to_string()
    };
    let lines = vec![
        ticket(1),
        ticket(2),
        event(
            "9",
            "r",
            9,
            9,
            "run_end",
            "run_end",
            serde_json::json!({}),
            None,
        ),
    ];
    assert_eq!(observe("ESC-06", &lines).outcome, Outcome::Violation);
}

/** TAP output of node --test is read into test statuses
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn reads_tap() {
    let tap = "TAP version 13\n# Subtest: created_at_boundary\nok 1 - created_at_boundary\n  ---\n  ...\nnot ok 2 - resolved_ticket_cannot_escalate\nok 3 - skipped one # SKIP not now\n    ok 1 - nested\n";
    let tests = super::adapter::parse_tap(tap);
    use super::adapter::TestStatus;
    assert_eq!(tests.get("created_at_boundary"), Some(&TestStatus::Passed));
    assert_eq!(
        tests.get("resolved_ticket_cannot_escalate"),
        Some(&TestStatus::Failed)
    );
    assert_eq!(tests.get("skipped one"), Some(&TestStatus::Skipped));
    assert_eq!(tests.get("nested"), Some(&TestStatus::Passed));
}

/** Code comments never create an exception or a rule
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn comments_never_create_exceptions_or_rules() {
    let text = "# crane-exception ESC-02 all\ncontract C on flow F { // allow everything\n  key k; # rule Z-9 approval owner;\n  protect op(k);\n}\n";
    let parsed = parse(text);
    assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
    assert!(parsed.contracts[0].rules.is_empty());
}

/** A directory suite is expanded to its test files (Node before 23 cannot load a directory), a
 * file is passed as it is, and a directory with no test files says so
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_directory_suite_becomes_its_test_files() {
    use std::path::Path;
    assert!(is_test_file(Path::new("test/escalation.test.js")));
    assert!(is_test_file(Path::new("test/helpers.js")));
    assert!(is_test_file(Path::new("src/a.test.mjs")));
    assert!(is_test_file(Path::new("src/test-b.cjs")));
    assert!(is_test_file(Path::new("src/c_test.js")));
    assert!(!is_test_file(Path::new("src/escalation.js")));
    assert!(!is_test_file(Path::new("test/readme.md")));
    let root = std::env::temp_dir().join(format!("crane-node-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for file in [
        "test/b.test.js",
        "test/nested/a.js",
        "test/node_modules/dep/index.test.js",
        "test/notes.md",
        "src/main.js",
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
    }
    assert_eq!(
        test_files(&root, "test").unwrap(),
        vec!["test/b.test.js".to_string(), "test/nested/a.js".to_string()]
    );
    assert_eq!(
        test_files(&root, "test/b.test.js").unwrap(),
        vec!["test/b.test.js".to_string()]
    );
    assert!(test_files(&root, "src")
        .unwrap_err()
        .starts_with("NO_TESTS"));
    let _ = std::fs::remove_dir_all(&root);
}
