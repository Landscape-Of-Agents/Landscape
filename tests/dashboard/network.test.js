"use strict";
// Tests of the DataSea Agents pages' pure functions (src/server/dashboard/network.js), run with
// 'node --test tests/dashboard/*.test.js'. The review preset fixture is the topology 'crane network init
// --preset review --task MER-184 --tenant demo --suite "npm test" --write "src/**" --revisions 2'
// drafted (tests/fixtures/network/dashboard/review-preset.json), so the page is checked against
// what Crane writes, not against a hand-made copy.

const test = require("node:test");
const assert = require("node:assert/strict");
const path = require("node:path");

require(path.join(__dirname, "../../src/server/dashboard/network.js"));
const LIB = globalThis.FOXX_NETWORK_LIB;
const PRESET = require(path.join(__dirname, "../fixtures/network/dashboard/review-preset.json"));

/** A deep copy of the preset */
const preset = () => JSON.parse(JSON.stringify(PRESET));

test("the wizard drafts the same review workflow Crane drafts", () => {
  const { topology, commands } = LIB.draftFrom({ task: "MER-184", tenant: "demo", write: "src/**", suite: "npm test", revisions: 2, owner: "D" });
  const shape = (value) => ({
    nodes: value.nodes.map((node) => ({ id: node.id, role: node.role, operations: node.operations, read_scopes: node.read_scopes, write_scopes: node.write_scopes, commands: node.commands, subscribes: node.subscribes, result_evidence: node.result_evidence, budgets: node.budgets, activation: node.activation })),
    edges: value.edges.map((edge) => ({ id: edge.id, from: edge.from, to: edge.to, kinds: edge.kinds, bound: edge.bound || null, prerequisite: edge.prerequisite, intent: edge.intent })),
    joins: value.joins, limits: value.limits, task_id: value.task_id, tenant_id: value.tenant_id,
  });
  assert.deepEqual(shape(topology), shape(PRESET));
  assert.equal(commands[0], "crane network init --preset review --task MER-184 --tenant demo --write src/** --suite 'npm test' --revisions 2");
  assert.match(commands[2], /^crane network approve --confirm VERSION --reason /);
});

test("the graph and the table show the same edges in the same order", () => {
  const graph = LIB.graphOf(PRESET, []);
  const table = LIB.tableOf(graph);
  assert.deepEqual(graph.nodes.map((node) => node.id), ["editor", "reviewer", "tester"]);
  assert.deepEqual(table.map((row) => [row.edge, row.from, row.to]), graph.edges.map((edge) => [edge.id, edge.from, edge.to]));
  assert.deepEqual(table.map((row) => row.edge), ["e-inspect", "e-revise", "e-test", "e-report"]);
  const revise = table.find((row) => row.edge === "e-revise");
  assert.equal(revise.bound, "2× changes_requested, then stop_run");
  assert.match(graph.edges[1].label, /at most 2× changes_requested/);
});

test("a fleet is drawn per member, and as one node when collapsed", () => {
  const topology = preset();
  const reviewer = topology.nodes.find((node) => node.id === "reviewer");
  topology.nodes = topology.nodes.filter((node) => node.id !== "reviewer").concat([Object.assign({}, reviewer, { id: "rev-a" }), Object.assign({}, reviewer, { id: "rev-b" })]);
  topology.fleets = [{ id: "reviewers", members: ["rev-a", "rev-b"] }];
  topology.edges = [{ id: "e-fleet", from: "editor", to: "fleet:reviewers", kinds: ["inspection.request"], prerequisite: false }];
  const open = LIB.graphOf(topology, []);
  assert.deepEqual(open.edges.map((edge) => edge.to), ["rev-a", "rev-b"]);
  const folded = LIB.graphOf(topology, ["fleet:reviewers"]);
  assert.deepEqual(folded.nodes.map((node) => node.id), ["editor", "tester", "fleet:reviewers"]);
  assert.deepEqual(folded.nodes[2].members, ["rev-a", "rev-b"]);
  assert.deepEqual(folded.edges.map((edge) => [edge.from, edge.to]), [["editor", "fleet:reviewers"]]);
  assert.deepEqual(LIB.tableOf(folded).map((row) => row.to), ["fleet:reviewers"]);
});

test("the message preview agrees with the broker's decisions on the preset", () => {
  // The same cases as the Rust unit test sends_follow_edges_and_operations
  const allowed = LIB.preview(PRESET, "editor", "reviewer", "inspection.request");
  assert.equal(allowed.decision, "ALLOW");
  assert.equal(allowed.code, "EDGE_PERMITS");
  assert.equal(LIB.preview(PRESET, "reviewer", "tester", "work.request").code, "OPERATION_NOT_ALLOWED");
  assert.equal(LIB.preview(PRESET, "tester", "reviewer", "completion").code, "NO_EDGE");
  assert.equal(LIB.preview(PRESET, "ghost", "reviewer", "context").code, "UNKNOWN_NODE");
  const gated = LIB.preview(PRESET, "editor", "tester", "work.request");
  assert.equal(gated.decision, "ALLOW");
  assert.equal(gated.gate, "j-reviewed");
});

test("an unbounded cycle is found with its exact path, and the preset has none", () => {
  assert.equal(LIB.unboundedCycle(PRESET), null);
  const topology = preset();
  delete topology.edges.find((edge) => edge.id === "e-revise").bound;
  const cycle = LIB.unboundedCycle(topology);
  assert.deepEqual(cycle, ["editor", "reviewer", "editor"]);
  assert.deepEqual([...LIB.pathEdges(cycle)], ["editor>reviewer", "reviewer>editor"]);
});

test("saved positions win over the role columns, and unknown ids are ignored", () => {
  const graph = LIB.graphOf(PRESET, []);
  const places = LIB.positionsOf(graph, { nodes: { reviewer: { x: 7, y: 9 }, ghost: { x: 1, y: 1 } } });
  assert.deepEqual(places.reviewer, { x: 7, y: 9 });
  assert.equal(places.ghost, undefined);
  assert.ok(places.editor.x < places.tester.x);
});

test("search and filters narrow agents; a stale heartbeat is its own filter", () => {
  const agents = [
    { id: "editor", role: "editor", provider: "claude", presence: "online", operator: "enabled", stale_heartbeat: false, current_task: "MER-184" },
    { id: "reviewer", role: "reviewer", provider: "local", presence: "disconnected", operator: "enabled", stale_heartbeat: true },
    { id: "tester", role: "tester", provider: "local", presence: "idle", operator: "paused", stale_heartbeat: false },
  ];
  const ids = (query, filters) => agents.filter((agent) => LIB.matches(agent, query, filters)).map((agent) => agent.id);
  assert.deepEqual(ids("mer-184", {}), ["editor"]);
  assert.deepEqual(ids("", { operator: "paused" }), ["tester"]);
  assert.deepEqual(ids("", { stale: true }), ["reviewer"]);
  assert.deepEqual(ids("local", { presence: "idle" }), ["tester"]);
});

test("control commands are the CLI's, and revocation needs a separate confirmation", () => {
  assert.equal(LIB.controlCommand("pause", "reviewer"), "crane agent pause reviewer --reason ...");
  assert.equal(LIB.controlCommand("revoke", "reviewer", { reason: "left the team" }), "crane agent revoke reviewer --reason 'left the team'");
  assert.equal(LIB.controlCommand("revoke", "reviewer", { confirmed: true }), "crane agent revoke reviewer --reason ... --yes");
  assert.equal(LIB.controlCommand("reroute", "reviewer", { to: "rev-b" }), "crane agent reroute reviewer --to rev-b --reason ...");
  assert.equal(LIB.quote("it's"), "'it'\\''s'");
});

test("the permissions a draft grants list every node, edge, and gate", () => {
  const lines = LIB.grants(PRESET);
  assert.ok(lines.includes("+ reviewer (reviewer, local): artifact.read, flow.context.read, work.accept, work.report, inspection.result"));
  assert.ok(lines.some((line) => line.startsWith("    writes nothing") ));
  assert.ok(lines.some((line) => line.startsWith("+ e-report tester → editor: completion, failure, progress · at most 2× fail")));
  assert.ok(lines.includes("+ gate j-reviewed: tester waits for all of reviewer (pass)"));
});

const LIVE = require(path.join(__dirname, "../fixtures/network/dashboard/live-report.json")).data;

test("the live snapshot says which node holds the work, what is held, and which edges carry it", () => {
  const live = LIB.liveOf(LIVE);
  assert.deepEqual(Object.keys(live.active), ["build"]);
  assert.equal(live.active.build[0].kind, "work.request");
  assert.equal(live.waiting.check[0].state, "HELD");
  assert.ok(live.held.has("e-build-check"));
  assert.equal(live.inFlight["e-build-check"], 1);
  assert.equal(live.at, LIVE.live.at);
  assert.deepEqual(LIB.liveOf({}).runs, []);
});

test("a snapshot is labeled with its age and called stale after ten minutes", () => {
  assert.equal(LIB.freshness(1000, 1000 + 30000).stale, false);
  assert.equal(LIB.freshness(1000, 1000 + 5 * 60000).text, "5 min ago");
  assert.equal(LIB.freshness(1000, 1000 + 11 * 60000).stale, true);
  assert.equal(LIB.freshness(null, 5).stale, true);
});

test("delivery controls are commands a person runs on a machine", () => {
  assert.equal(LIB.deliveryCommand("release", "m-2"), "crane message release m-2 --reason ...");
  assert.equal(LIB.deliveryCommand("redirect", "m-2", { to: "plan", reason: "wrong node" }), "crane message redirect m-2 --to plan --reason 'wrong node'");
  assert.equal(LIB.deliveryCommand("edge_hold", "e-build-check"), "crane network edge hold e-build-check --reason ...");
});

test("a pipeline without review roles is laid out left to right along its edges", () => {
  const places = LIB.positionsOf(LIB.graphOf(LIVE.topology, []), {});
  assert.ok(places.plan.x < places.build.x && places.build.x < places.check.x);
});
