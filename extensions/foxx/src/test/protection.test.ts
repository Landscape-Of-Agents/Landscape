// Unit tests of the session protection helpers (node --test), against what the real Crane printed.
// src/test/fixtures: protection-status-active.json ('crane session status --format json' during an
// enforce session for Claude on MER-184 limited to src/tickets/**, after an edit of the ticket card
// that waits for an owner, two calls of an unknown tool, and a write outside the task's scope) and
// protection-status-off.json (a repository that has not enabled session protection).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { coverageLabel, explain, newNotices, ProtectionStatus, statusItem, validId, words } from "../core/protection";

/**
 * The data of an envelope Crane printed.
 * @param name file name in src/test/fixtures
 * @returns data
 */
function data<T>(name: string): T {
  return JSON.parse(readFileSync(join(__dirname, "..", "..", "src", "test", "fixtures", name), "utf8")).data as T;
}

const active = data<ProtectionStatus>("protection-status-active.json");
const off = data<ProtectionStatus>("protection-status-off.json");

test("the status item shows mode, agent, task, and time left, and hides without the feature", () => {
  const session = active.session!;
  const now = session.expires_at - 30 * 60;
  const item = statusItem(active, now);
  assert.equal(item.visible, true);
  assert.equal(item.text, "$(shield) enforce · claude · MER-184 · 30m");
  assert.match(item.tooltip, new RegExp(`^Session ${session.id} \\(generation ${session.generation}\\) active`));
  assert.match(item.tooltip, /1 waiting for approval/);
  assert.equal(item.tone, "warning", "an operation waits for an owner");
  assert.equal(statusItem(active, session.expires_at + 1).text, "$(shield) enforce · claude · MER-184 · expired");
  assert.equal(statusItem(active, session.expires_at + 1).tone, "error");
  assert.equal(statusItem(off, now).visible, false);
  assert.equal(statusItem(undefined, now).visible, false);
  const ended = { ...active, session: { ...session, state: "closed" } };
  assert.equal(statusItem(ended, now).text, "$(shield) No session");
});

test("the coverage table has six layers, each with words, a reason, and a fix where one exists", () => {
  const rows = active.coverage!;
  assert.deepEqual(rows.map((row) => row.layer), [1, 2, 3, 4, 5, 6]);
  assert.deepEqual(rows.map((row) => row.name), ["Session administration", "Pre-tool evaluation", "Sandboxed execution", "Post-execution verification", "Independent CI verification", "Evidence"]);
  for (const row of rows) {
    assert.ok(row.reason.length > 0, row.name);
    const [label, icon] = coverageLabel(row.status);
    assert.ok(label && icon, `${row.status} is named in words with an icon`);
  }
  assert.equal(rows[0].status, "active");
  // This machine runs Windows: isolation is off, and the row says so with the fix
  assert.equal(rows[2].status, "off");
  assert.match(rows[2].fix, /bubblewrap/);
  assert.equal(coverageLabel("unavailable")[0], "Unavailable");
});

test("blocked actions answer what, which rule, and what next, grouped by rule and tool", () => {
  const notices = active.notices!;
  const unknown = notices.find((notice) => notice.rule === "UNKNOWN_TOOL")!;
  assert.equal(unknown.count, 2, "the two calls are one group");
  const explained = explain(unknown);
  assert.equal(explained.attempted, "FancyTool was stopped (2×)");
  assert.match(explained.rule, /^UNKNOWN_TOOL: /);
  assert.match(explained.next, /known tool|owner changes the policy/);
  const owner = explain(notices.find((notice) => notice.rule === "OWNER_APPROVAL")!);
  assert.equal(owner.attempted, "Edit on src/tickets/TicketCard.ts waits for an owner");
  assert.match(owner.next, /^an owner approves it: crane session approve op_[0-9a-f]{20}$/);
  assert.equal(owner.ops[0], active.pending_approvals![0].op, "the same op ID as the approval queue");
  const scope = explain(notices.find((notice) => notice.rule === "OUT_OF_TASK_SCOPE")!);
  assert.equal(scope.attempted, "Write on src/billing/RefundService.ts was stopped");
});

test("repeated notices are announced once per growth of their group", () => {
  const notices = active.notices!;
  assert.deepEqual(newNotices(notices, notices), [], "nothing new");
  const before = notices.map((notice) => (notice.rule === "UNKNOWN_TOOL" ? { ...notice, count: 1 } : notice));
  const lines = newNotices(before, notices);
  assert.equal(lines.length, 1);
  assert.match(lines[0], /^Crane blocked FancyTool: UNKNOWN_TOOL: /);
  const fresh = newNotices([], notices);
  assert.equal(fresh.length, 3);
  assert.ok(fresh.some((line) => line.startsWith("Crane is holding Edit: OWNER_APPROVAL")));
});

test("IDs are checked before they reach a command line", () => {
  assert.ok(validId("ses", active.session!.id));
  assert.ok(validId("op", active.pending_approvals![0].op));
  assert.ok(validId("q", "q_7c60986c4c51"));
  assert.equal(validId("op", "op_1; rm -rf /"), false);
  assert.equal(validId("ses", "op_0123456789abcdef"), false);
  assert.equal(words(7500), "2h 5m");
  assert.equal(words(59), "59s");
});
