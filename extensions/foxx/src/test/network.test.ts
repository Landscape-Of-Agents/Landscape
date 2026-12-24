// Unit tests of the editor-independent agent network code (node --test), against what the real Crane
// CLI printed for the MER-184 review workflow (src/test/fixtures/network-*: the patch an editor
// sent, the send envelope, the reviewer's inbox, a refused send, the lease, the reviewer's reply,
// the editor's inbox with the finding, and the agent list).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import {
  acceptArgs,
  AgentRow,
  artifactDigest,
  contextArgs,
  InboxData,
  inboxArgs,
  itemText,
  mayUpdate,
  parseEnvelope,
  patchFiles,
  presenceLabel,
  previewLines,
  refusalText,
  replyArgs,
  requestArgs,
  reviewerActions,
  stateLabel,
  threadOf,
} from "../core/network";

/**
 * Read a fixture printed by Crane.
 * @param name file name in src/test/fixtures
 * @returns its text
 */
function fixture(name: string): string {
  return readFileSync(join(__dirname, "..", "..", "src", "test", "fixtures", name), "utf8");
}

const patch = fixture("network-patch.diff");
const sent = parseEnvelope<{ message: { message_id: string; subject: { digest: string; revision: string } }; state: string }>(fixture("network-send.json"))!;
const inbox = parseEnvelope<InboxData>(fixture("network-inbox.json"))!.data!;
const editorInbox = parseEnvelope<InboxData>(fixture("network-inbox-editor.json"))!.data!;
const agents = parseEnvelope<{ agents: AgentRow[] }>(fixture("network-agents.json"))!.data!.agents;
const reviewer = agents.find((agent) => agent.id === "reviewer")!;

test("the patch digest is the one the broker recorded", () => {
  assert.equal(artifactDigest(patch), sent.data!.message.subject.digest);
  assert.equal(artifactDigest(patch).length, 128);
  assert.notEqual(artifactDigest(patch + " "), artifactDigest(patch));
  assert.deepEqual(patchFiles(patch), ["src/ui/TicketCard.tsx"]);
});

test("builds network arguments without a shell, ending in JSON output", () => {
  assert.deepEqual(inboxArgs("reviewer"), ["inbox", "--as", "reviewer", "--format", "json"]);
  assert.deepEqual(acceptArgs("m-1", "reviewer"), ["message", "accept", "m-1", "--as", "reviewer", "--format", "json"]);
  assert.deepEqual(contextArgs("m-1", "reviewer"), ["message", "context", "m-1", "--as", "reviewer", "--format", "json"]);
  const digest = artifactDigest(patch);
  assert.deepEqual(
    requestArgs({ from: "editor", to: "reviewer", revision: "302f853", patchFile: "/tmp/p.diff", question: " Does the UI preserve the escalation eligibility rule? ", dueMinutes: 60 }, digest),
    ["message", "send", "--as", "editor", "--to", "reviewer", "--kind", "inspection.request", "--revision", "302f853", "--patch", "/tmp/p.diff", "--question", "Does the UI preserve the escalation eligibility rule?", "--due", "60", "--key", `vscode:reviewer:302f853:${digest.slice(0, 16)}`, "--format", "json"],
  );
  assert.deepEqual(
    replyArgs({ node: "reviewer", messageId: "m-1", verdict: "changes_requested", digest, findings: ["Show the SLA deadline ", " a | b"], evidence: [], lease: 1 }),
    ["message", "reply", "m-1", "--as", "reviewer", "--kind", "inspection.result", "--verdict", "changes_requested", "--digest", digest, "--finding", "Show the SLA deadline | a / b", "--lease", "1", "--format", "json"],
  );
  assert.ok(replyArgs({ node: "reviewer", messageId: "m-1", verdict: "pass", digest, findings: [], evidence: ["flow_context"], lease: 2 }).join(" ").includes("--evidence flow_context --lease 2"));
});

test("the preview names the recipient, scope, digest, due time, and question, and what it may not do", () => {
  const lines = previewLines({ from: "editor", to: "reviewer", revision: "302f853", patchFile: "p.diff", question: "Is eligibility preserved?", dueMinutes: 60 }, patch, reviewer);
  assert.equal(lines[0], "To: reviewer (reviewer, local; idle)");
  assert.equal(lines[2], "Scope: src/ui/TicketCard.tsx");
  assert.equal(lines[3], `Patch digest: ${sent.data!.message.subject.digest.slice(0, 16)}… (${Buffer.byteLength(patch, "utf8")} bytes)`);
  assert.equal(lines[4], "Due: in 60 minutes");
  assert.equal(lines[5], "Question: Is eligibility preserved?");
  assert.ok(lines.includes("The recipient may read the patch but cannot edit the checkout: a message never grants tool access."));
  const offline = previewLines({ from: "editor", to: "reviewer", revision: "r", patchFile: "p", question: "" }, patch, { ...reviewer, presence: "unknown" });
  assert.ok(offline.some((line) => line.includes("WAITING_FOR_AGENT")));
});

test("states are spelled out, and a stale heartbeat is not a pause", () => {
  assert.equal(stateLabel("WAITING_FOR_AGENT"), "Waiting for the agent to connect");
  assert.equal(stateLabel("SUPERSEDED"), "Superseded by a newer revision");
  assert.equal(stateLabel("NEW_STATE"), "new state");
  assert.equal(presenceLabel({ presence: "disconnected", operator: "enabled", stale_heartbeat: true }), "heartbeat stopped (not paused)");
  assert.equal(presenceLabel({ presence: "idle", operator: "paused", stale_heartbeat: false }), "paused by an operator");
  assert.equal(presenceLabel({ presence: "unknown", operator: "enabled", stale_heartbeat: false }), "never connected");
});

test("the reviewer's inbox shows the request with its question, and offers the three actions", () => {
  const [request] = inbox.open;
  const text = itemText(request, "reviewer");
  assert.equal(text.label, "inspection.request from editor");
  assert.equal(text.description, "Delivered, not acknowledged · m-1");
  assert.match(text.tooltip, /Question: Does the UI preserve the escalation eligibility rule\?/);
  assert.match(text.tooltip, /Revision 302f853 · patch-1 \(fc5a178ebdaebc0b\)/);
  const actions = reviewerActions(request, "reviewer", reviewer.operations);
  assert.deepEqual(actions.map((action) => [action.title, action.enabled]), [["Inspect diff", true], ["Request changes", true], ["Return finding", true]]);
  // The editor sees no reviewer actions on its own request, and nobody acts on a closed one
  assert.deepEqual(reviewerActions(request, "editor", reviewer.operations), []);
  const closed = reviewerActions({ ...request, state: "SUPERSEDED" }, "reviewer", reviewer.operations);
  assert.ok(closed.every((action) => !action.enabled && action.why === "the request is superseded by a newer revision"));
  const tester = agents.find((agent) => agent.id === "tester")!;
  assert.equal(reviewerActions(request, "reviewer", tester.operations)[1].why, "this node may not return inspection results");
});

test("the editor's inbox carries the finding in its thread", () => {
  const result = editorInbox.open.find((item) => item.kind === "inspection.result")!;
  const text = itemText(result, "editor");
  assert.equal(text.label, "inspection.result · changes requested from reviewer");
  assert.match(text.tooltip, /Findings: Show the SLA deadline computed from createdAt/);
  assert.deepEqual(threadOf([...editorInbox.open, ...inbox.open], result.thread_id).map((item) => item.message_id), ["m-1", "m-2"]);
});

test("a refusal is shown with its code and next step", () => {
  const refused = parseEnvelope<{ refusal: { code: string; message: string; next: string } }>(fixture("network-refused.json"));
  assert.equal(refusalText(refused), "OPERATION_NOT_ALLOWED: 'reviewer' (reviewer) may not 'work.request', which sending work.request needs. Next: send a kind your node allows, or request the operation from the owner");
  assert.equal(refusalText(undefined), "Crane printed no JSON");
});

test("a background refresh waits while the person is typing", () => {
  assert.equal(mayUpdate(10_000, 12_000), false);
  assert.equal(mayUpdate(10_000, 14_000), true);
  assert.equal(mayUpdate(0, Date.now()), true);
});
