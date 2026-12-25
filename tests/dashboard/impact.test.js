"use strict";
// Tests of the DataSea Flow page's change impact functions (src/server/dashboard/impact.js), run
// with 'node --test tests/dashboard/*.test.js'. The fixture is what 'crane flow report --format
// json' printed at the end of scripts/demo-impact.sh (tests/fixtures/impact/dashboard/
// flow-report.json; FLOW_REPORT=FILE uses a fresh one): the person's reports of the MER-184 demo
// (the clock change as a patch and staged, the button-label change as a range, a formatter-only
// edit), with the Restricted 'jobs' zone removed on the machine before upload.

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

require(path.join(__dirname, "../../src/server/dashboard/impact.js"));
const LIB = globalThis.FOXX_IMPACT_LIB;
const REPORT = (() => {
  const read = JSON.parse(fs.readFileSync(process.env.FLOW_REPORT || path.join(__dirname, "../fixtures/impact/dashboard/flow-report.json"), "utf8"));
  return read.command === "flow.report" ? read.data : read;
})();
const reports = LIB.reportsOf(REPORT.impact, "TicketEscalation");
const byKind = (kind) => reports.find((report) => report.subject.kind === kind);

test("the flow's reports are listed newest first, and another flow has none", () => {
  assert.ok(reports.length >= 3, "the demo's reports touch TicketEscalation");
  for (let index = 1; index < reports.length; index += 1) assert.ok(reports[index - 1].requested_at >= reports[index].requested_at);
  assert.deepEqual(LIB.reportsOf(REPORT.impact, "Billing"), []);
  assert.deepEqual(LIB.reportsOf(null, "TicketEscalation"), [], "a machine without change impact sends nothing");
  assert.ok(reports.every((report) => report.schema === "crane-impact/v1" && report.subject.viewer === "person"));
});

test("the staged clock change shows its five lines, state, and coverage", () => {
  const staged = byKind("staged");
  assert.equal(LIB.stateLabel(staged), "Staged");
  assert.match(LIB.headline(staged), /^Staged · \w{10} → \w{10} · coverage complete$/);
  assert.equal(staged.summary[0].text, "canEscalate now reads updatedAt instead of createdAt.");
  assert.ok(staged.summary.length <= 5);
  assert.ok(staged.summary.map((line) => line.text.split(/\s+/).length + 1).reduce((a, b) => a + b, 0) <= 90);
  for (const line of staged.summary) assert.equal(LIB.evidenceOf(staged, line.evidence).length, line.evidence.length, line.label);
});

test("the Restricted zone is absent from the upload: lines, findings, totals, and evidence", () => {
  const text = JSON.stringify(REPORT.impact);
  assert.ok(!text.includes("EscalationWorker"));
  assert.ok(!text.includes("src/jobs/"));
  const staged = byKind("staged");
  assert.equal(staged.totals.upstream, staged.upstream.length, "totals count only what is shown");
  assert.equal(staged.subject.worktree, "", "the machine's path is not uploaded");
});

test("Why? has four groups of three with the rest counted, and tests are never shown as passed", () => {
  const staged = byKind("staged");
  const groups = LIB.groups(staged);
  assert.deepEqual(groups.map((group) => group.title), ["Callers and consumers", "Dependencies and effects", "Contracts and tests", "Coverage gaps"]);
  for (const group of groups) {
    assert.ok(group.entries.length <= LIB.PREVIEW);
    assert.equal(group.remainder, Math.max(0, group.total - LIB.PREVIEW));
  }
  assert.ok(groups[1].remainder >= 1, "the clock change has more than three effects");
  assert.ok(groups[2].entries.every((entry) => !entry.title.startsWith("Test ") || entry.detail.endsWith("not run")));
  assert.ok(!JSON.stringify(REPORT.impact).includes("PASSED"));
});

test("a path reads from the change outward", () => {
  const staged = byKind("staged");
  const route = staged.upstream.find((finding) => finding.distance === 2);
  const lines = LIB.pathList(route);
  assert.equal(lines[0], "EscalationService.canEscalate: the change");
  assert.match(lines[1], /^is called by TicketController\.escalate at src\/http\/TicketController\.ts:\d+$/);
  assert.match(lines[2], /POST \/tickets\/\{id\}\/escalate/);
});

test("comparing the label change with the clock change shows what became and stopped being affected", () => {
  const range = byKind("range");
  const staged = byKind("staged");
  const [older, newer] = staged.requested_at <= range.requested_at ? [staged, range] : [range, staged];
  const diff = LIB.compare(older, newer);
  const clockFirst = older === staged;
  const gone = (clockFirst ? diff.removed : diff.added).map((finding) => finding.entity);
  const come = (clockFirst ? diff.added : diff.removed).map((finding) => finding.entity);
  assert.ok(gone.includes("TicketController.escalate"), JSON.stringify(gone));
  assert.ok(come.includes("TicketList"), JSON.stringify(come));
  assert.deepEqual(diff.coverage, ["complete", "complete"]);
  assert.deepEqual(LIB.compare(staged, staged).added, [], "a report compared with itself shows nothing new");
});
