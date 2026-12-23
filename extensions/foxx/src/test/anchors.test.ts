// Unit tests of the editor-independent anchor code (node --test), against JSON the real Crane CLI
// printed for the MER-184 fixture (src/test/fixtures: a current lookup, a stale one after the
// eligibility check switched to updatedAt, and the review queue).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import {
  accessLabel,
  addArgs,
  ANCHOR_CONTRACT,
  contextArgs,
  crumbChoices,
  decisionsFor,
  decorationLabel,
  escapeMarkdown,
  hoverMarkdown,
  Lookup,
  parseEnvelope,
  placeOf,
  QueueRow,
  reviewArgs,
  reviewLabel,
} from "../core/anchors";
import { ACTIONS } from "../core/actions";

/**
 * Read a fixture printed by Crane.
 * @param name file name in src/test/fixtures
 * @returns its text
 */
function fixture(name: string): string {
  return readFileSync(join(__dirname, "..", "..", "src", "test", "fixtures", name), "utf8");
}

const links = { evidence: "command:e", uses: "command:u", preview: "command:p" };

test("builds anchor arguments without a shell, ending in JSON output", () => {
  assert.equal(placeOf("a.ts", 7), "a.ts:7");
  assert.equal(placeOf("a.ts", 7, 13), "a.ts:7-13");
  assert.deepEqual(
    addArgs({ file: "src/e.ts", startLine: 8, meaning: "Use createdAt; never restart it.", owner: " Merchant Support ", tests: ["a", "b"], mode: "guidance", dryRun: true }),
    ["anchor", "add", "--at", "src/e.ts:8", "--meaning", "Use createdAt; never restart it.", "--owner", "Merchant Support", "--test", "a,b", "--dry-run", "--format", "json"],
  );
  assert.deepEqual(addArgs({ file: "a.ts", startLine: 1, endLine: 4, scope: 1, meaning: "m", mode: "protect", buffer: "/tmp/b.ts" }).slice(4), ["--meaning", "m", "--scope", "1", "--mode", "protect", "--buffer", "/tmp/b.ts", "--format", "json"]);
  assert.deepEqual(contextArgs("a.ts", 9, { agent: true, task: "MER-184" }), ["context", "--at", "a.ts:9", "--agent", "--task", "MER-184", "--format", "json"]);
  assert.deepEqual(reviewArgs("a-1", "approve", "ok", "abc"), ["anchor", "review", "a-1", "approve", "--reason", "ok", "--evidence", "abc", "--format", "json"]);
  assert.deepEqual(reviewArgs("a-1", "reject", "no", "abc"), ["anchor", "review", "a-1", "reject", "--reason", "no", "--format", "json"], "evidence is pinned only when approving meaning");
});

test("reads the lookup Crane prints (contract crane-anchor/v1) and renders the hover", () => {
  const envelope = parseEnvelope<Lookup>(fixture("anchor-current.json"));
  assert.ok(envelope && envelope.data);
  const lookup = envelope.data;
  assert.equal(lookup.contract, ANCHOR_CONTRACT);
  assert.equal(lookup.anchor_id, "a-1");
  assert.equal(reviewLabel(lookup), `Current at ${lookup.revision.slice(0, 4)}…`);
  assert.equal(accessLabel(lookup), "Edit allowed for MER-184");
  const hover = hoverMarkdown(lookup, links);
  for (const expected of ["**Eligibility**", "a-1 v1", "Use createdAt for the SLA clock", "`ticket.createdAt`", "| Review | Current", "| Access | Edit allowed for MER-184 |", "| Owner | Merchant Support |", "eligibility\\_uses\\_creation\\_time", "[Show evidence](command:e)", "[Where used](command:u)", "[Preview agent context](command:p)"]) {
    assert.ok(hover.includes(expected), `${expected} in:\n${hover}`);
  }
});

test("a stale lookup says so in words, with what changed since the review", () => {
  const envelope = parseEnvelope<Lookup>(fixture("anchor-stale.json"));
  assert.ok(envelope && envelope.data);
  assert.equal(envelope.status, "unresolved");
  const lookup = envelope.data;
  assert.equal(reviewLabel(lookup), "Stale (BODY_CHANGED): review it again");
  const hover = hoverMarkdown(lookup, links);
  assert.ok(hover.includes("**Changed since review:** − reads ticket.createdAt · \\+ reads ticket.updatedAt"), hover);
});

test("access and review labels never rely on color", () => {
  const base = { access: { read: true, edit: false, decision: "DENY", rule_id: "selection:ABCD1234", rules: [] }, scope: { flow_id: null, zone_id: null, task_id: null, session_id: null } };
  assert.equal(accessLabel(base), "Read only (selection:ABCD1234)");
  assert.equal(accessLabel({ ...base, access: { ...base.access, decision: "REQUIRE_APPROVAL" } }), "Edit needs a person's approval");
  assert.equal(accessLabel({ ...base, access: { ...base.access, read: false } }), "Not readable in this session");
  assert.equal(reviewLabel({ review: "STALE", binding: "AMBIGUOUS", reasons: [], revision: "x" }), "Ambiguous: a person must rebind it");
  assert.equal(reviewLabel({ review: "CURRENT", binding: "RELOCATED", reasons: [], revision: "worktree:abcdef" }), "Current at abcd… (moved)");
});

test("labels queue rows and offers only the review decisions that apply", () => {
  const envelope = parseEnvelope<{ rows: QueueRow[] }>(fixture("anchor-list.json"));
  const row = envelope?.data?.rows[0];
  assert.ok(row);
  assert.equal(decorationLabel(row), "⚓ a-1 Eligibility · stale", "captured after the behavior change");
  assert.equal(row.reasons[0].code, "BODY_CHANGED");
  assert.equal(row.now?.end_line, 13);
  assert.deepEqual(decisionsFor(row), [], "a stale anchor without a draft is drafted again before review");
  assert.deepEqual(decisionsFor({ status: "pending", mode: "guidance", pending_draft: true }), ["approve", "request-changes", "reject"]);
  assert.deepEqual(decisionsFor({ status: "current", mode: "protect", pending_draft: false }), ["approve-policy"], "policy is approved separately");
  assert.equal(decorationLabel({ anchor_id: "a-2", title: "T", status: "changes_requested", mode: "target" }), "⚓ a-2 T · changes requested · target");
});

test("the breadcrumb lists the smallest entity first with its exact lines", () => {
  const choices = crumbChoices([
    { level: 0, kind: "method", qualified: "EscalationService.canEscalate", path: "src/e.ts", start_line: 7, end_line: 13, chosen: true },
    { level: 1, kind: "class", qualified: "EscalationService", path: "src/e.ts", start_line: 4, end_line: 22, chosen: false },
  ]);
  assert.deepEqual(choices.map((choice) => choice.label), ["method EscalationService.canEscalate", "class EscalationService"]);
  assert.equal(choices[0].description, "src/e.ts lines 7–13 · smallest");
});

test("text from people and code is escaped in hovers, and Attach meaning is a panel action", () => {
  assert.equal(escapeMarkdown("[x](command:evil) *b*"), "\\[x\\]\\(command:evil\\) \\*b\\*");
  const action = ACTIONS.find((item) => item.id === "anchor");
  assert.ok(action && action.needsSelection && action.label === "Attach meaning");
});
