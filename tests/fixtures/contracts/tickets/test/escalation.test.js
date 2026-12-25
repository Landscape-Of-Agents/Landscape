// The escalation rule under a controlled clock. Test names are what contracts require by name.
const test = require("node:test");
const assert = require("node:assert");
const clock = require("../src/tickets/clock");
const store = require("../src/tickets/store");
const trace = require("../src/tickets/trace");
const { dispatch } = require("../src/http/router");
require("../src/tickets/routes");

const SLA = 240 * 60000;

function escalate(caller, id, level) {
  return dispatch("POST", "/tickets/:id/escalate", { caller, params: { id }, body: { level } });
}

function fresh(name) {
  store.reset();
  clock.set(1_000_000);
  trace.begin(name);
}

test("created_at_boundary", () => {
  fresh("created_at_boundary");
  store.createTicket("T-1", "alice");
  clock.advance(SLA - 1);
  assert.strictEqual(escalate("alice", "T-1", 1).ok, false, "one millisecond before the SLA");
  clock.advance(1);
  assert.strictEqual(escalate("alice", "T-1", 1).ok, true, "exactly at the SLA");
  clock.advance(1);
  assert.strictEqual(escalate("alice", "T-1", 2).ok, true, "after the SLA, the next level");
  trace.end();
});

test("update_does_not_reset_clock", () => {
  fresh("update_does_not_reset_clock");
  store.createTicket("T-2", "alice");
  clock.advance(SLA - 10);
  store.updateTicket("T-2", { title: "still broken", createdAt: clock.now() });
  clock.advance(10);
  assert.strictEqual(store.getTicket("T-2").createdAt, 1_000_000);
  assert.strictEqual(escalate("alice", "T-2", 1).ok, true);
  trace.end();
});

test("resolved_ticket_cannot_escalate", () => {
  fresh("resolved_ticket_cannot_escalate");
  store.createTicket("T-3", "alice");
  clock.advance(SLA + 1);
  store.resolveTicket("T-3");
  assert.deepStrictEqual(escalate("alice", "T-3", 1), { ok: false, reason: "resolved" });
  trace.end();
});

test("caller_must_own_ticket", () => {
  fresh("caller_must_own_ticket");
  store.createTicket("T-4", "alice");
  clock.advance(SLA + 1);
  assert.deepStrictEqual(escalate("mallory", "T-4", 1), { ok: false, reason: "not_owner" });
  trace.end();
});

test("repeat_unlocks_once", () => {
  fresh("repeat_unlocks_once");
  store.createTicket("T-5", "alice");
  clock.advance(SLA);
  assert.strictEqual(escalate("alice", "T-5", 1).ok, true);
  assert.deepStrictEqual(escalate("alice", "T-5", 1), { ok: false, reason: "wrong_level" });
  assert.strictEqual(store.getTicket("T-5").level, 1);
  trace.end();
});

test("concurrent_tickets_do_not_share_evidence", () => {
  fresh("concurrent_tickets_do_not_share_evidence");
  store.createTicket("T-6", "alice");
  clock.advance(SLA);
  store.createTicket("T-7", "alice");
  assert.strictEqual(escalate("alice", "T-6", 1).ok, true);
  assert.deepStrictEqual(escalate("alice", "T-7", 1), { ok: false, reason: "sla_not_elapsed" });
  trace.end();
});
