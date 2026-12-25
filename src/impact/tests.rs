// Unit tests of change impact analysis, on in-memory file sets through the same pipeline as the
// CLI (analyze::analyze_texts): the two MER-184 demo patches against golden summaries, a removed
// parameter, an unresolved rename, formatting only, a diamond, a cycle, a computed call, events with
// and without consumers, a missing schema, a partial parse, a budget cutoff, reads versus writes,
// tests that stay recommendations, a hypothetical query, redaction, determinism, and the five-line
// and 90-word limit.

use std::collections::BTreeMap;
use std::path::Path;

use super::analyze::{analyze_texts, Request, Target};
use super::model::Report;
use super::summary::{word_count, MAX_LINES, MAX_WORDS};

/** The merchant fixture's files
 * Input
    - None
 * Output
    - BTreeMap<String, String>
*/
fn merchant() -> BTreeMap<String, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/impact/merchant");
    let mut files = BTreeMap::new();
    let mut pending = vec![root.clone()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let relative = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                files.insert(
                    relative,
                    std::fs::read_to_string(&path)
                        .unwrap()
                        .replace("\r\n", "\n"),
                );
            }
        }
    }
    files
}

/** Apply one sed-style substitution file (s/OLD/NEW/) to one file of a set
 * Input
    - files: &BTreeMap<String, String> - the set
    - path: &str - file to change
    - patch: &str - fixture name under tests/fixtures/impact/patches
 * Output
    - BTreeMap<String, String>
*/
fn patched(files: &BTreeMap<String, String>, path: &str, patch: &str) -> BTreeMap<String, String> {
    let script = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/fixtures/impact/patches/{patch}.sed")),
    )
    .unwrap();
    let line = script.trim();
    let body = line.strip_prefix("s/").unwrap().strip_suffix('/').unwrap();
    let (old, new) = body.split_once('/').unwrap();
    let mut changed = files.clone();
    let text = changed.get_mut(path).unwrap();
    assert!(text.contains(old), "{patch} does not apply to {path}");
    *text = text.replacen(old, new, 1);
    changed
}

/** The golden summary lines of a demo patch
 * Input
    - name: &str - golden file under tests/fixtures/impact/golden
 * Output
    - Vec<String>
*/
fn golden(name: &str) -> Vec<String> {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/fixtures/impact/golden/{name}.txt")),
    )
    .unwrap()
    .replace("\r\n", "\n")
    .lines()
    .map(String::from)
    .collect()
}

/** The summary as label-padded lines, the way the CLI prints them without evidence
 * Input
    - report: &Report - report
 * Output
    - Vec<String>
*/
fn rendered(report: &Report) -> Vec<String> {
    report
        .summary
        .iter()
        .map(|line| format!("{:<11} {}", line.label, line.text))
        .collect()
}

/** A request with the default bounds
 * Input
    - None
 * Output
    - Request
*/
fn request() -> Request {
    let mut request = Request::new(Target::Staged);
    request.use_cache = false;
    request
}

/** Analyze two small file sets given as (path, text) pairs
 * Input
    - base: &[(&str, &str)] - base files
    - candidate: &[(&str, &str)] - candidate files
 * Output
    - Report
*/
fn run(base: &[(&str, &str)], candidate: &[(&str, &str)]) -> Report {
    let set = |files: &[(&str, &str)]| {
        files
            .iter()
            .map(|(path, text)| ((*path).to_string(), (*text).to_string()))
            .collect::<BTreeMap<_, _>>()
    };
    analyze_texts(set(base), set(candidate), &request())
}

/** Check the summary limits of a report
 * Input
    - report: &Report - report
 * Output
    - None (panics on failure)
*/
fn within_limits(report: &Report) {
    assert!(report.summary.len() <= MAX_LINES, "{:#?}", report.summary);
    assert!(
        word_count(&report.summary) <= MAX_WORDS,
        "{} words: {:#?}",
        word_count(&report.summary),
        report.summary
    );
}

/** The clock change: a field substitution with field-level evidence on both sides, the two callers
 * that use the decision, the writer that now influences it, no claimed write, and the tests most
 * likely to catch it, exactly as the golden summary says
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_clock_change_matches_its_golden_summary_and_evidence() {
    let base = merchant();
    let candidate = patched(&base, "src/escalation/EscalationService.ts", "sla-clock");
    let report = analyze_texts(base, candidate, &request());
    assert_eq!(rendered(&report), golden("sla-clock"));
    within_limits(&report);
    let changed = &report.changed[0];
    assert_eq!(changed.qualified, "EscalationService.canEscalate");
    let substitution = changed
        .details
        .iter()
        .find(|detail| detail.kind == "field_substitution")
        .unwrap();
    assert_eq!(substitution.before.as_deref(), Some("ticket.createdAt"));
    assert_eq!(substitution.after.as_deref(), Some("ticket.updatedAt"));
    let sides = substitution
        .evidence
        .iter()
        .map(|id| report.evidence_of(id).unwrap().location.clone().unwrap())
        .collect::<Vec<_>>();
    assert_eq!((sides[0].side.as_str(), sides[0].start_line), ("base", 11));
    assert_eq!(
        (sides[1].side.as_str(), sides[1].start_line),
        ("candidate", 11)
    );
    // No write is claimed: the diff has none, and the only writer is outside it
    assert!(!changed
        .details
        .iter()
        .any(|detail| detail.kind.starts_with("writes")));
    assert!(!report
        .downstream
        .iter()
        .any(|finding| finding.severity == "mutation"));
    let writer = report
        .downstream
        .iter()
        .find(|finding| finding.entity == "TicketStore.touch")
        .unwrap();
    assert_eq!(
        (writer.distance, writer.certainty.as_str()),
        (2, "declared")
    );
    // Callers are labeled as using the decision, never as broken
    let callers = report
        .upstream
        .iter()
        .filter(|finding| finding.distance == 1)
        .map(|finding| finding.entity.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        callers,
        ["TicketController.escalate", "EscalationWorker.run"]
    );
    assert!(report
        .upstream
        .iter()
        .all(|finding| finding.severity != "breaking"));
    // Every summary line's evidence exists in the report
    for line in &report.summary {
        for id in &line.evidence {
            assert!(report.evidence_of(id).is_some(), "{id} of {line:?}");
        }
    }
    assert!(report.evidence.iter().all(|evidence| evidence
        .location
        .as_ref()
        .is_none_or(|location| !location.path.is_empty())));
}

/** The UI change: a literal only, presentation only, its one renderer and its own test, and no
 * backend effect implied
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_ui_change_matches_its_golden_summary_and_implies_no_backend_change() {
    let base = merchant();
    let candidate = patched(&base, "src/ui/TicketCard.tsx", "ui-label");
    let report = analyze_texts(base, candidate, &request());
    assert_eq!(rendered(&report), golden("ui-label"));
    within_limits(&report);
    assert_eq!(report.changed.len(), 1);
    assert_eq!(report.changed[0].details[0].kind, "literal");
    assert!(
        report
            .downstream
            .iter()
            .all(|finding| finding.severity == "secondary"),
        "{:#?}",
        report.downstream
    );
    let text = serde_json::to_string(&report.summary)
        .unwrap()
        .to_lowercase();
    for word in [
        "escalationservice",
        "canescalate",
        "ticketstore",
        "write",
        "table",
    ] {
        assert!(
            !text.contains(word) || word == "write" && text.contains("no read, write"),
            "{word} in {text}"
        );
    }
}

/** A removed public parameter surfaces the caller that still passes it, from the base graph
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_removed_parameter_surfaces_the_affected_caller() {
    let report = run(
        &[
            ("src/price.ts", "export function price(amount: number, rate: number): number {\n  return amount * rate;\n}\n"),
            ("src/cart.ts", "import { price } from \"./price\";\n\nexport function total(): number {\n  return price(10, 2);\n}\n"),
        ],
        &[
            ("src/price.ts", "export function price(amount: number): number {\n  return amount * 2;\n}\n"),
            ("src/cart.ts", "import { price } from \"./price\";\n\nexport function total(): number {\n  return price(10, 2);\n}\n"),
        ],
    );
    let caller = report
        .upstream
        .iter()
        .find(|finding| finding.entity == "total")
        .unwrap();
    assert_eq!(caller.severity, "breaking", "{caller:#?}");
    assert!(
        caller.severity_reason.contains("2 argument(s)"),
        "{}",
        caller.severity_reason
    );
    assert!(caller.evidence.iter().any(|id| report
        .evidence_of(id)
        .unwrap()
        .label
        .contains("passes 2 argument(s)")));
    assert!(
        report
            .summary
            .iter()
            .any(|line| line.label == "Risk" && line.text.starts_with("Compatibility break")),
        "{:#?}",
        report.summary
    );
    within_limits(&report);
    // Removed outright: the caller exists only in the base graph, and is still found there
    let gone = run(
        &[
            ("src/price.ts", "export function price(amount: number, rate: number): number {\n  return amount * rate;\n}\n"),
            ("src/cart.ts", "import { price } from \"./price\";\n\nexport function total(): number {\n  return price(10, 2);\n}\n"),
        ],
        &[
            ("src/price.ts", "export const unit = 1;\n"),
            ("src/cart.ts", "import { price } from \"./price\";\n\nexport function total(): number {\n  return price(10, 2);\n}\n"),
        ],
    );
    let caller = gone
        .upstream
        .iter()
        .find(|finding| finding.entity == "total")
        .unwrap();
    assert_eq!(
        caller.old.as_ref().map(|location| location.side.as_str()),
        Some("base"),
        "{caller:#?}"
    );
}

/** A renamed function whose old name is still called has no resolved binding: a gap, not a pass
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_rename_without_a_resolved_binding_is_a_gap() {
    let report = run(
        &[
            ("src/math.ts", "export function computeTotal(items: number[]): number {\n  return items.reduce((sum, item) => sum + item, 0);\n}\n"),
            ("src/use.ts", "import { computeTotal } from \"./math\";\n\nexport function report(items: number[]) {\n  return computeTotal(items);\n}\n"),
        ],
        &[
            ("src/math.ts", "export function computeSum(items: number[]): number {\n  return items.reduce((sum, item) => sum + item, 0);\n}\n"),
            ("src/use.ts", "import { computeTotal } from \"./math\";\n\nexport function report(items: number[]) {\n  return computeTotal(items);\n}\n"),
        ],
    );
    assert_eq!(report.changed[0].change, "renamed");
    assert_eq!(report.coverage.status, "partial");
    let gap = report
        .coverage
        .gaps
        .iter()
        .find(|gap| gap.code == "UNRESOLVED_RENAME")
        .unwrap();
    assert!(
        gap.relevant && gap.message.contains("src/use.ts"),
        "{gap:?}"
    );
    assert!(
        report
            .summary
            .iter()
            .any(|line| line.label == "Risk" && line.text.contains("unresolved")),
        "{:#?}",
        report.summary
    );
}

/** A formatter-only change under a known parser makes no risk claim
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn formatting_only_makes_no_risk_claim() {
    let report = run(
        &[(
            "src/a.ts",
            "export function add(a: number, b: number): number {\n  return a + b;\n}\n",
        )],
        &[(
            "src/a.ts",
            "export function add(a: number, b: number): number {\n    return a+b\n}\n",
        )],
    );
    assert!(!report.semantic_change);
    assert_eq!(report.summary.len(), 1, "{:#?}", report.summary);
    assert_eq!(
        report.summary[0].text,
        "No semantic change detected in analyzed code (1 reformatted)."
    );
    assert!(report.upstream.is_empty() && report.downstream.is_empty());
}

/** A diamond gives one affected entity with its alternative path counted
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_diamond_gives_one_entity_with_two_paths() {
    let core = "export function core(value: number): number {\n  return value + 1;\n}\n";
    let files = |core_text: &'static str| {
        vec![
            ("src/core.ts", core_text),
            ("src/left.ts", "import { core } from \"./core\";\nexport function left(value: number) {\n  return core(value);\n}\n"),
            ("src/right.ts", "import { core } from \"./core\";\nexport function right(value: number) {\n  return core(value) * 2;\n}\n"),
            ("src/top.ts", "import { left } from \"./left\";\nimport { right } from \"./right\";\nexport function top(value: number) {\n  return left(value) + right(value);\n}\n"),
        ]
    };
    let report = run(
        &files(core),
        &files("export function core(value: number): number {\n  return value + 2;\n}\n"),
    );
    let top = report
        .upstream
        .iter()
        .filter(|finding| finding.entity == "top")
        .collect::<Vec<_>>();
    assert_eq!(top.len(), 1, "{:#?}", report.upstream);
    assert_eq!((top[0].distance, top[0].alternatives), (2, 1));
    assert_eq!(report.totals.upstream, 3);
}

/** A cycle terminates and is collapsed
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_cycle_terminates() {
    let text = |step: &str| {
        format!("export function ping(n: number): number {{\n  return n > 0 ? pong(n - {step}) : 0;\n}}\n\nexport function pong(n: number): number {{\n  return ping(n);\n}}\n")
    };
    let report = run(
        &[("src/loop.ts", &text("1"))],
        &[("src/loop.ts", &text("2"))],
    );
    let pong = report
        .upstream
        .iter()
        .find(|finding| finding.entity == "pong")
        .unwrap();
    assert_eq!(pong.distance, 1);
    assert!(
        pong.gaps.iter().any(|gap| gap.contains("cycle")),
        "{pong:#?}"
    );
}

/** A computed call, an event without a consumer, and a missing schema are incomplete coverage;
 * a known consumer is labeled as a consumer
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn unresolvable_spots_are_incomplete_coverage() {
    let pay = |payload: &str| {
        format!("import {{ bus }} from \"./bus\";\nimport {{ db }} from \"./db\";\nconst handlers: any = {{}};\nexport function pay(id: string, kind: string) {{\n  bus.emit(\"order.paid\", {payload});\n  bus.emit(\"order.audited\", {{ id }});\n  handlers[kind](id);\n  return db.query(\"SELECT id FROM invoices WHERE id = $1\", [id]);\n}}\n")
    };
    let shared = [
        ("src/bus.ts", "import { EventEmitter } from \"events\";\nexport const bus = new EventEmitter();\n"),
        ("src/audit.ts", "import { bus } from \"./bus\";\nexport function record(event: { id: string }) {\n  return event.id;\n}\nbus.on(\"order.audited\", record);\n"),
        ("src/db.ts", "export const db = { query(text: string, values: unknown[]) { return [text, values]; } };\n"),
    ];
    let (before, after) = (pay("{ id }"), pay("{ id, at: 1 }"));
    let mut base = shared.to_vec();
    base.push(("src/pay.ts", &before));
    let mut candidate = shared.to_vec();
    candidate.push(("src/pay.ts", &after));
    let report = run(&base, &candidate);
    let codes = report
        .coverage
        .gaps
        .iter()
        .filter(|gap| gap.relevant)
        .map(|gap| gap.code.as_str())
        .collect::<Vec<_>>();
    for code in ["DYNAMIC_CALL", "EXTERNAL_EVENT_CONSUMER", "MISSING_SCHEMA"] {
        assert!(
            codes.contains(&code),
            "{code} missing from {codes:?}\n{:#?}\n{:#?}",
            report.changed,
            report.downstream
        );
    }
    assert_eq!(report.coverage.status, "partial");
    assert!(
        report.summary.iter().any(|line| line.label == "Gap"),
        "{:#?}",
        report.summary
    );
    within_limits(&report);
    let consumer = report
        .downstream
        .iter()
        .find(|finding| finding.entity == "record")
        .unwrap();
    assert!(consumer.relation.contains("consumes"), "{consumer:#?}");
    assert!(consumer.relation.contains("order.audited"), "{consumer:#?}");
}

/** A changed file that no longer parses completely is partial coverage, never "no change"
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_partial_parse_is_incomplete_coverage() {
    let report = run(
        &[("src/a.ts", "export function one() {\n  return 1;\n}\n")],
        &[("src/a.ts", "export function one() {\n  return 1;\n}\nexport function two() {\n  if (ready) {\n    return 2;\n")],
    );
    assert!(
        report
            .coverage
            .gaps
            .iter()
            .any(|gap| gap.code == "PARSE_INCOMPLETE" && gap.relevant),
        "{:#?}",
        report.coverage
    );
    assert_eq!(report.coverage.status, "partial");
    assert!(
        report
            .summary
            .iter()
            .all(|line| !line.text.starts_with("No semantic change")),
        "{:#?}",
        report.summary
    );
    assert!(
        report.summary.iter().any(|line| line.label == "Gap"),
        "{:#?}",
        report.summary
    );
}

/** A module-level change outside every entity is named as untraced, not dropped
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_module_level_change_is_a_gap() {
    let report = run(
        &[("src/wire.ts", "import { bus } from \"./bus\";\nexport function record() {\n  return 1;\n}\nbus.on(\"a\", record);\n")],
        &[("src/wire.ts", "import { bus } from \"./bus\";\nexport function record() {\n  return 1;\n}\nbus.on(\"b\", record);\n")],
    );
    assert!(
        report
            .coverage
            .gaps
            .iter()
            .any(|gap| gap.code == "TOP_LEVEL_CHANGE" && gap.relevant),
        "{:#?}",
        report.coverage
    );
    assert!(
        report
            .summary
            .iter()
            .all(|line| !line.text.starts_with("No semantic change")),
        "{:#?}",
        report.summary
    );
}

/** A budget cutoff is reported as such, never as an empty result
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_budget_cutoff_is_reported() {
    let chain = |body: &'static str| {
        vec![
            ("src/c.ts", "export function a() { return b(); }\nexport function b() { return c(); }\nexport function c() { return d(); }\nexport function d() { return e(); }\nexport function e() { return f(); }\n"),
            ("src/f.ts", body),
        ]
    };
    let set = |files: Vec<(&str, &str)>| {
        files
            .into_iter()
            .map(|(path, text)| (path.to_string(), text.to_string()))
            .collect::<BTreeMap<_, _>>()
    };
    let mut request = request();
    request.hops = 6;
    request.node_budget = 3;
    let report = analyze_texts(
        set(chain("export function f() { return 1; }\n")),
        set(chain("export function f() { return 2; }\n")),
        &request,
    );
    assert!(report.coverage.truncated);
    assert!(report
        .coverage
        .gaps
        .iter()
        .any(|gap| gap.code == "BUDGET_CUTOFF" && gap.relevant));
    assert_eq!(report.coverage.status, "partial");
}

/** A new read is not a mutation; a new write is
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn reads_are_not_mutations() {
    let types = (
        "src/types.ts",
        "export interface Order {\n  total: number;\n  paid: boolean;\n}\n",
    );
    let read = run(
        &[types, ("src/o.ts", "import { Order } from \"./types\";\nexport function check(order: Order) {\n  return true;\n}\n")],
        &[types, ("src/o.ts", "import { Order } from \"./types\";\nexport function check(order: Order) {\n  return order.total > 0;\n}\n")],
    );
    let field = read
        .downstream
        .iter()
        .find(|finding| finding.entity == "Order.total")
        .unwrap();
    assert_eq!(field.severity, "behavior");
    assert!(read
        .downstream
        .iter()
        .all(|finding| finding.severity != "mutation"));
    assert!(read
        .summary
        .iter()
        .any(|line| line.text.contains("No direct write appears in this diff.")));
    let write = run(
        &[types, ("src/o.ts", "import { Order } from \"./types\";\nexport function settle(order: Order) {\n  return order.total;\n}\n")],
        &[types, ("src/o.ts", "import { Order } from \"./types\";\nexport function settle(order: Order) {\n  order.paid = true;\n  return order.total;\n}\n")],
    );
    assert!(
        write
            .downstream
            .iter()
            .any(|finding| finding.severity == "mutation" && finding.entity == "Order.paid"),
        "{:#?}",
        write.downstream
    );
    assert!(
        write
            .summary
            .iter()
            .any(|line| line.text.contains("It now writes order.paid.")),
        "{:#?}",
        write.summary
    );
}

/** A linked or referencing test stays a recommendation: no execution outcome, never passed
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn tests_stay_recommendations() {
    let base = merchant();
    let candidate = patched(&base, "src/escalation/EscalationService.ts", "sla-clock");
    let report = analyze_texts(base, candidate, &request());
    assert!(!report.tests.is_empty());
    assert!(report.tests.iter().all(|test| test.state == "suggested"));
    let json = serde_json::to_string(&report).unwrap();
    for word in ["\"passed\"", "\"PASSED\"", "\"execution\"", "\"SUCCESS\""] {
        assert!(!json.contains(word), "{word}");
    }
}

/** A symbol query without a patch is labeled hypothetical
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn a_symbol_query_is_hypothetical() {
    let files = merchant();
    let mut request = request();
    request.target = Target::At {
        path: "src/escalation/EscalationService.ts".into(),
        line: 8,
    };
    let report = analyze_texts(files.clone(), files, &request);
    assert!(report.subject.hypothetical);
    assert_eq!(report.summary[0].label, "Subject");
    assert!(report.summary[0].text.contains("Hypothetical"));
    assert!(report
        .upstream
        .iter()
        .any(|finding| finding.entity == "TicketController.escalate"));
    within_limits(&report);
}

/** Redaction removes hidden code from findings, totals, evidence, and the regenerated summary
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn hidden_code_is_absent_from_text_json_and_evidence() {
    let base = merchant();
    let candidate = patched(&base, "src/escalation/EscalationService.ts", "sla-clock");
    let mut report = analyze_texts(base, candidate, &request());
    assert!(serde_json::to_string(&report)
        .unwrap()
        .contains("EscalationWorker"));
    super::store::redact(&mut report, &|path: &str| path.starts_with("src/jobs/"));
    let json = serde_json::to_string(&report).unwrap();
    assert!(
        !json.contains("EscalationWorker") && !json.contains("src/jobs/"),
        "{json}"
    );
    assert!(report
        .summary
        .iter()
        .all(|line| !line.text.contains("EscalationWorker")));
    assert_eq!(report.totals.upstream, report.upstream.len());
    within_limits(&report);
}

/** The same inputs give the same report
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn reports_are_deterministic() {
    let base = merchant();
    let candidate = patched(&base, "src/escalation/EscalationService.ts", "sla-clock");
    let mut first = analyze_texts(base.clone(), candidate.clone(), &request());
    let mut second = analyze_texts(base, candidate, &request());
    first.requested_at = 0;
    second.requested_at = 0;
    assert_eq!(
        serde_json::to_string(&first).unwrap(),
        serde_json::to_string(&second).unwrap()
    );
}

/** The summary never exceeds five lines and 90 words, even with long names and every line used
 * Input
    - None
 * Output
    - None (panics on failure)
*/
#[test]
fn the_summary_stays_within_five_lines_and_ninety_words() {
    let long = "averyveryverylongdescriptivename";
    let mut base = vec![("src/types.ts".to_string(), "export interface Account {\n  balanceInMinorUnitsAfterSettlement: number;\n  balanceInMinorUnitsBeforeSettlement: number;\n}\n".to_string())];
    let mut candidate = base.clone();
    let callee = format!("import {{ Account }} from \"./types\";\nexport function {long}Decision(account: Account): boolean {{\n  return account.balanceInMinorUnitsBeforeSettlement > 0;\n}}\n");
    base.push(("src/decide.ts".into(), callee.clone()));
    candidate.push(("src/decide.ts".into(), callee.replace("Before", "After")));
    for index in 0..8 {
        let caller = format!("import {{ {long}Decision }} from \"./decide\";\nconst table: any = {{}};\nexport function {long}Caller{index}(account: any) {{\n  table[account.kind](account);\n  return {long}Decision(account);\n}}\n");
        base.push((format!("src/caller{index}.ts"), caller.clone()));
        candidate.push((format!("src/caller{index}.ts"), caller));
    }
    base.push(("test/decide.test.ts".into(), format!("import {{ {long}Decision }} from \"../src/decide\";\nit(\"{long}_balance_before_settlement_is_used\", () => {{ {long}Decision({{}} as any); }});\nit(\"{long}_balance_after_settlement_boundary\", () => {{ {long}Decision({{}} as any); }});\n")));
    candidate.push(base.last().unwrap().clone());
    let report = analyze_texts(
        base.into_iter().collect(),
        candidate.into_iter().collect(),
        &request(),
    );
    within_limits(&report);
    assert_eq!(report.coverage.status, "partial");
    assert!(
        report.summary.iter().any(|line| line.label == "Gap"),
        "the gap keeps its line: {:#?}",
        report.summary
    );
    assert!(report.summary.iter().any(|line| line.label == "Verify"));
}
