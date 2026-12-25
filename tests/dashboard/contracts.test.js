"use strict";
// Tests of the DataSea Flow page's contract functions (src/server/dashboard/contracts.js), run with
// 'node --test tests/dashboard/*.test.js'. The fixture is what 'crane flow contract status --format
// json' printed for the MER-184 demo (tests/fixtures/contracts/dashboard/status.json): the signed
// EscalationEligibility contract, a current merge run on the branch with the fast-track route and
// the legacy entry (ESC-02 blocking, ESC-10 advisory), and an older run of an earlier commit.

const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");

require(path.join(__dirname, "../../src/server/dashboard/contracts.js"));
const LIB = globalThis.FOXX_CONTRACTS_LIB;
const STATUS = require(path.join(__dirname, "../fixtures/contracts/dashboard/status.json"));

test("the selected flow shows its signed contract with version, owner, gate and rules", () => {
  const contracts = LIB.contractsOf(STATUS, "TicketEscalation");
  assert.equal(contracts.length, 1);
  const [contract] = contracts;
  assert.equal(contract.name, "EscalationEligibility");
  assert.equal(contract.state, "active");
  assert.equal(contract.version, 1);
  assert.match(contract.policy_version, /^cv_[0-9a-f]{16}$/);
  assert.equal(contract.owner, "support-platform");
  assert.equal(contract.gate, "merge");
  assert.deepEqual(contract.rules.map((rule) => rule.id), ["ESC-01", "ESC-02", "ESC-03", "ESC-04", "ESC-05", "ESC-06", "ESC-07", "ESC-08", "ESC-09", "ESC-10"]);
  assert.deepEqual(LIB.contractsOf(STATUS, "OtherFlow"), []);
  assert.deepEqual(LIB.commandsFor(contract), ["crane flow contract verify EscalationEligibility", "crane flow contract show EscalationEligibility --version 1", "crane flow contract history EscalationEligibility"]);
});

test("a current run is blocked by the blocking violation and also lists the advisory one", () => {
  const [latest] = LIB.runsOf(STATUS, "TicketEscalation");
  assert.equal(latest.verdict.current, true);
  assert.match(latest.verdict.text, /^Blocked at merge on [0-9a-f]{12}: a blocking rule is violated$/);
  const open = LIB.ordered(latest.results).filter((result) => result.outcome !== "SATISFIED");
  assert.deepEqual(open.map((result) => [result.rule, result.outcome, result.severity, result.enforced]), [
    ["ESC-02", "VIOLATION", "blocking", true],
    ["ESC-10", "VIOLATION", "advisory", false],
  ]);
  // Each result links to the run's revision and the contract version it applied
  assert.ok(open.every((result) => result.revision === latest.revision && result.contract_version === 1));
  assert.deepEqual(latest.contracts.map((contract) => [contract.name, contract.version]), [["EscalationEligibility", 1]]);
});

test("the path list and the highlighted graph come from the same witness", () => {
  const [latest] = LIB.runsOf(STATUS, "TicketEscalation");
  const blocking = latest.results.find((result) => result.rule === "ESC-02" && result.outcome === "VIOLATION");
  const lines = blocking.witness.map(LIB.stepLine);
  assert.equal(lines[0], "src/tickets/routes.js:6  callback at src/tickets/routes.js:6  entry");
  assert.equal(lines[lines.length - 1], "src/tickets/handlers.js:23  fastTrackEscalation  calls unlockLevel(ticketId, level)");
  const graph = LIB.pathGraph(blocking.witness);
  assert.deepEqual(graph.nodes.map((node) => node.label), ["callback at src/tickets/routes.js:6", "fastTrackEscalation"]);
  assert.deepEqual(graph.nodes.filter((node) => node.highlight).map((node) => node.label), ["fastTrackEscalation"]);
  assert.equal(graph.edges.length, 1);
});

test("an older run says in words that it is not current; it never reads as a pass", () => {
  const runs = LIB.runsOf(STATUS, "TicketEscalation");
  const old = runs[runs.length - 1];
  assert.equal(old.verdict.current, false);
  assert.match(old.verdict.text, /^Not current: it evaluated [0-9a-f]{12}, the checkout is at [0-9a-f]{12} or the signed policy changed since\. It says nothing about the current code\.$/);
  assert.equal(old.verdict.tone, "");
  // Even a run that passed is not shown as passing once it is not current
  assert.equal(LIB.verdict({ ...old, passes: true, current: false }, STATUS.head).current, false);
});

test("every outcome has words, and color is never the only signal", () => {
  for (const outcome of ["SATISFIED", "VIOLATION", "UNRESOLVED", "PENDING_EVIDENCE", "NOT_APPLICABLE", "EXCEPTION_APPLIED"]) assert.ok(LIB.outcomeText(outcome).length > 3);
  assert.equal(LIB.outcomeText("EXCEPTION_APPLIED"), "exception applied (not a pass)");
  assert.notEqual(LIB.outcomeTone("EXCEPTION_APPLIED"), "ok");
});
