// Unit tests of the flow contract helpers (node --test), against what the real Crane printed for the
// MER-184 fixture with two changes on one branch: a fast-track route that skips the SLA check
// (ESC-02, blocking) and a legacy module that reaches the write through the guarded handler
// (ESC-10, advisory). src/test/fixtures: contract-verify.json ('crane flow contract verify --base
// main --head HEAD'), contract-explain.json (its explain, current) and contract-explain-stale.json
// (the same result after another commit).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { composeSpec, ComposeHead, ContractReport, craneArgs, diagnosticsFrom, ExplainData, inScope, parseCall, placeOf, quickActions, sentence, splitTop } from "../core/contracts";

/**
 * The data of an envelope Crane printed.
 * @param name file name in src/test/fixtures
 * @returns data
 */
function data<T>(name: string): T {
  return JSON.parse(readFileSync(join(__dirname, "..", "..", "src", "test", "fixtures", name), "utf8")).data as T;
}

const report = data<{ report: ContractReport }>("contract-verify.json").report;
const current = data<ExplainData>("contract-explain.json");
const stale = data<ExplainData>("contract-explain-stale.json");

test("one blocking and one advisory violation are underlined at their earliest actionable place", () => {
  const { placed, unplaced } = diagnosticsFrom(report);
  assert.equal(unplaced.length, 0);
  assert.deepEqual(placed.map((item) => [item.code, item.file, item.line, item.severity]), [
    ["ESC-10 VIOLATION", "src/legacy/escalate.js", 7, "warning"],
    ["ESC-02 VIOLATION", "src/tickets/handlers.js", 23, "error"],
  ]);
  const blocking = placed.find((item) => item.code.startsWith("ESC-02"))!;
  assert.match(blocking.message, /^ESC-02 Required eligibility check missing \[violation, static, blocking\] \(EscalationEligibility v1\)/);
  assert.match(blocking.message, /fastTrackEscalation → unlockLevel\(ticketId, level\)/);
  assert.match(blocking.message, /Next: Call slaElapsed\(ticketId\) on this route/);
  assert.match(placed[0].message, /\[violation, static, advisory\]/);
});

test("the diagnostic expands to the path, step by step, from the route to the write", () => {
  const blocking = diagnosticsFrom(report).placed.find((item) => item.code.startsWith("ESC-02"))!;
  assert.deepEqual(blocking.related.map((step) => `${step.file}:${step.line}`), ["src/tickets/routes.js:6", "src/tickets/routes.js:6", "src/tickets/handlers.js:20", "src/tickets/handlers.js:21", "src/tickets/handlers.js:22", "src/tickets/handlers.js:23"]);
  assert.match(blocking.related[5].message, /^6\. fastTrackEscalation: calls unlockLevel\(ticketId, level\)$/);
});

test("a stale result is information that says why, never an error and never a pass", () => {
  assert.equal(stale.stale, true);
  const { placed } = diagnosticsFrom(stale, stale.stale_reasons);
  assert.ok(placed.length >= 2);
  assert.ok(placed.every((item) => item.severity === "information"));
  assert.ok(placed.every((item) => /^Stale result: the result is for baf2e7aa2856/.test(item.message)));
  assert.equal(stale.passes, false);
  // The current explain of the same run places the same results
  assert.equal(current.stale, false);
  assert.deepEqual(diagnosticsFrom(current).placed.map((item) => item.code), diagnosticsFrom(report).placed.map((item) => item.code));
});

test("satisfied and not-applicable results are not shown; a result without a place goes to the panel", () => {
  const trace = { ...report.results.find((item) => item.rule === "ESC-02")!, method: "trace", outcome: "UNRESOLVED", witness: [], actions: [], gap: null };
  const { placed, unplaced } = diagnosticsFrom({ results: [trace, ...report.results.filter((item) => item.outcome === "SATISFIED")] });
  assert.equal(placed.length, 0);
  assert.deepEqual(unplaced.map((item) => item.method), ["trace"]);
  assert.equal(placeOf(trace), undefined);
});

test("the actions are Open source (where the path starts), Run tests and Request owner review", () => {
  const blocking = report.results.find((item) => item.rule === "ESC-02" && item.outcome === "VIOLATION")!;
  const actions = quickActions(blocking);
  assert.deepEqual(actions.map((action) => action.kind), ["open", "run", "review"]);
  assert.deepEqual([actions[0].file, actions[0].line], ["src/tickets/routes.js", 6]);
  assert.deepEqual(actions[1].args, ["flow", "contract", "verify", "EscalationEligibility", "--tests"]);
  assert.deepEqual(actions[2].args?.slice(0, 5), ["flow", "contract", "explain", "ESC-02", "--request-review"]);
  assert.equal(craneArgs("rm -rf /"), undefined);
});

const head: ComposeHead = {
  name: "EscalationEligibility",
  flow: "TicketEscalation",
  owner: "support-platform",
  scope: "src/tickets/**",
  keys: "ticket.id, requested_level",
  protect: "unlockLevel(ticket.id, requested_level)",
  invalidate: "updateTicket(ticket.id, _), resolveTicket(ticket.id)",
  tests: "test",
  gate: "merge",
};

test("the sentence builder becomes the spec 'crane flow contract compose' reads", () => {
  const built = composeSpec(head, [
    { template: "required_check", id: "ESC-02", title: "eligibility", check: "slaElapsed(ticket.id)", evidence: ["static", "trace"] },
    { template: "allowed_transition", id: "ESC-05", duration: "240m", event: "createTicket" },
    { template: "forbidden_path", id: "ESC-10", from: "src/legacy/**", severity: "advisory" },
  ]);
  assert.deepEqual(built.problems, {});
  const spec = built.spec as { contract: Record<string, unknown>; rules: Record<string, unknown>[] };
  assert.deepEqual(spec.contract.invalidate, [{ name: "updateTicket", args: ["ticket.id", "_"] }, { name: "resolveTicket", args: ["ticket.id"] }]);
  assert.deepEqual(spec.contract.protect, { name: "unlockLevel", args: ["ticket.id", "requested_level"] });
  assert.deepEqual(spec.rules[0].check, { name: "slaElapsed", args: ["ticket.id"] });
  assert.equal(spec.rules[0].expect, true);
  assert.equal(spec.rules[2].severity, "advisory");
});

test("unsupported conditions are explained at the field, before Crane is asked", () => {
  const built = composeSpec(head, [
    { template: "required_check", id: "ESC-02", check: "elapsed(ticket.id) > 240" },
    { template: "allowed_transition", id: "ESC-02", duration: "240" },
  ]);
  assert.equal(built.spec, undefined);
  assert.match(built.problems["rule-0-check"], /operators, comparisons and nested calls are not supported/);
  assert.match(built.problems["rule-1-id"], /used twice/);
  assert.match(built.problems["rule-1-duration"], /unit/);
  assert.match(built.problems["rule-1-event"], /event/);
  assert.match(composeSpec({ ...head, keys: "" }, []).problems.keys, /subject/);
});

test("each rule reads back as a sentence", () => {
  assert.equal(sentence({ template: "required_check", id: "x", check: "slaElapsed(ticket.id)" }, head.protect), "Blocking: before unlockLevel, slaElapsed(ticket.id) must return true for the same subject.");
  assert.equal(sentence({ template: "forbidden_path", id: "x", from: "src/legacy/**", severity: "advisory" }, head.protect), "Advisory: unlockLevel must not be reached from src/legacy/**.");
  assert.equal(sentence({ template: "allowed_transition", id: "x", per: "ticket.id, requested_level" }, head.protect), "Blocking: unlockLevel applies at most once per ticket.id, requested_level.");
});

test("calls, lists and scopes are read the way Crane reads them", () => {
  assert.deepEqual(parseCall("ownsTicket(ticket.id, _)").call, { name: "ownsTicket", args: ["ticket.id", "_"] });
  assert.deepEqual(parseCall("isUnresolved").call, { name: "isUnresolved", args: [] });
  assert.ok(parseCall("a(b(c))").problem);
  assert.deepEqual(splitTop("a(x, y), b(z)"), ["a(x, y)", "b(z)"]);
  assert.ok(inScope("src/tickets/handlers.js", ["src/tickets/**"]));
  assert.ok(inScope("src/tickets/a/b.js", ["src/tickets/**"]));
  assert.ok(!inScope("src/ticketsx/a.js", ["src/tickets/**"]));
  assert.ok(inScope("src/x.js", ["src/*.js"]) && !inScope("src/a/x.js", ["src/*.js"]));
});
