"use strict";
// Tests of the DataSea Sessions page's pure functions (src/server/dashboard/sessions.js), run with
// 'node --test tests/dashboard/'. The fixture is what 'crane session report --format json' printed
// after scripts/demo-protection.sh ran on Linux with bubblewrap (tests/fixtures/protection/
// session-report.json): a closed COMPLIANT enforce session linked to a CI verdict, a revoked
// enforce session, and a revoked isolated session with a promoted, a quarantined, and a failed run.

const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");

require(path.join(__dirname, "../../src/server/dashboard/sessions.js"));
const LIB = globalThis.FOXX_SESSIONS_LIB;
const REPORT = require(path.join(__dirname, "../fixtures/protection/session-report.json"));

test("the report names every outcome class and each session's counts add up", () => {
  assert.deepEqual(LIB.OUTCOMES.map((item) => item[0]), ["prevented", "observed", "quarantined", "applied", "failed", "unverified"]);
  for (const session of REPORT.sessions) {
    assert.deepEqual(Object.keys(session.counts).sort(), ["applied", "failed", "observed", "prevented", "quarantined", "unverified"]);
    const classified = session.timeline.filter((event) => event.outcome).length;
    const counted = Object.values(session.counts).reduce((sum, value) => sum + value, 0);
    assert.equal(counted, classified, session.id);
  }
  const isolated = REPORT.sessions.find((session) => session.mode === "isolated");
  assert.equal(isolated.counts.quarantined, 1);
  assert.equal(isolated.counts.applied, 1, "the promoted change only, not the worker's runs");
  assert.equal(isolated.counts.failed, 1, "the worker whose write the sandbox prevented");
});

test("filters by agent, task, mode, status, and outcome", () => {
  const all = REPORT.sessions;
  assert.deepEqual(LIB.valuesOf(all, "mode"), ["enforce", "isolated"]);
  assert.equal(LIB.filterSessions(all, { mode: "isolated" }).length, 1);
  assert.equal(LIB.filterSessions(all, { state: "closed" }).length, 1);
  assert.equal(LIB.filterSessions(all, { agent: "claude" }).length, 2);
  assert.equal(LIB.filterSessions(all, { task: "MER-185" }).length, 1);
  assert.equal(LIB.filterSessions(all, { outcome: "quarantined" }).length, 1);
  assert.equal(LIB.filterSessions(all, { outcome: "observed" }).length, 0);
  assert.equal(LIB.filterSessions(all, { search: "compliant" }).length, 1);
  assert.equal(LIB.filterSessions(all, {}).length, all.length);
  const totals = LIB.totals(all);
  assert.equal(totals.prevented, all.reduce((sum, session) => sum + session.counts.prevented, 0));
});

test("the timeline runs from the policy to the CI verdict with the same op IDs", () => {
  const closed = REPORT.sessions.find((session) => session.state === "closed");
  const stages = LIB.stagesOf(closed, REPORT.evidence);
  assert.deepEqual(Object.keys(stages), ["policy", "intended", "actual", "evidence", "ci"]);
  assert.match(LIB.describe(stages.policy[0]), /^Admitted under pv_[0-9a-f]{16}$/);
  assert.ok(stages.intended.some((event) => event.rule === "OUT_OF_TASK_SCOPE" && event.outcome === "prevented"));
  const approved = stages.intended.find((event) => event.event === "operation.approved");
  assert.ok(approved && /^op_[0-9a-f]{20}$/.test(approved.op));
  assert.ok(stages.actual.some((event) => event.event === "operation.observed" && event.op === approved.op && event.outcome === "applied"), "the approved op is the one that ran");
  const assessed = stages.actual.find((event) => event.event === "session.assessed");
  assert.equal(assessed.assessment, "COMPLIANT");
  assert.deepEqual(assessed.files.map((file) => [file.path, file.attribution]), [["src/tickets/TicketCard.ts", approved.op]]);
  assert.equal(stages.evidence[0].ok, true);
  // The machine's last verdict covered this session's evidence: the demo's last 'crane verify' was
  // the candidate that widened its own policy, which needs review
  assert.equal(stages.ci[0].assessment, REPORT.last_verdict.assessment);
  assert.equal(stages.ci[0].assessment, "SUSPICIOUS");
  assert.equal(stages.ci[0].head, REPORT.last_verdict.head);
  assert.match(LIB.describe(stages.ci[0]), /^Crane verify SUSPICIOUS/);
});

test("sessions without a verdict say so; commands depend on the state and are never run here", () => {
  const revoked = REPORT.sessions.find((session) => session.state === "revoked" && session.mode === "enforce");
  assert.equal(LIB.stagesOf(revoked, REPORT.evidence).ci.length, 0);
  assert.deepEqual(LIB.commandsFor(revoked), ["crane session status " + revoked.id]);
  assert.match(LIB.commandsFor({ id: "ses_1", state: "active" })[2], /^crane session revoke ses_1 --reason/);
  assert.match(LIB.commandsFor({ id: "ses_1", state: "paused" })[0], /^crane session resume ses_1/);
  const closed = REPORT.sessions.find((session) => session.state === "closed");
  assert.match(LIB.commandsFor(closed)[1], /^crane verify --base main --head HEAD --evidence/);
});

test("the upload carries structure only: no worktree, baseline, or approval reasons", () => {
  const text = JSON.stringify(REPORT);
  for (const session of REPORT.sessions) {
    assert.equal(session.baseline, undefined);
    assert.equal(session.approvals, undefined);
  }
  assert.ok(!/state_reason|demo done|emergency stop|the ticket card is the task/.test(text), "approval and control reasons stay on the machine");
  assert.ok(!/canEscalate|createdAt|updatedAt/.test(text), "no source code");
});
