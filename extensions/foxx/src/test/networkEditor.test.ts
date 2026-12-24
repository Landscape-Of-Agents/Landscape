// Unit tests of the agent network editor's pure side (node --test): the Crane arguments each edit
// runs, and the drawing of a topology with its live state, against what the real Crane printed for
// a pipeline plan -> build -> check where build holds the work and the edge to check is held
// (src/test/fixtures/network-show-pipeline.json, network-live.json, network-adapters.json).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { deliveryLine, drawing, edgeArgs, idProblem, joinArgs, limitsArgs, LiveSnapshot, liveLines, nodeArgs, presetArgs, switchArgs, Topology } from "../core/networkEditor";

/**
 * The data of an envelope Crane printed.
 * @param name file name in src/test/fixtures
 * @returns data
 */
function data<T>(name: string): T {
  return JSON.parse(readFileSync(join(__dirname, "..", "..", "src", "test", "fixtures", name), "utf8")).data as T;
}

const topology = data<{ topology: Topology }>("network-show-pipeline.json").topology;
const live = data<LiveSnapshot>("network-live.json");
const adapters = data<{ nodes: { node: string; model: string | null }[] }>("network-adapters.json").nodes;

test("a shape becomes 'crane network init' with its nodes, provider and laps", () => {
  assert.deepEqual(presetArgs({ shape: "ring", nodes: "a, b ,c", provider: "claude", laps: "3" }).args, ["network", "init", "--preset", "ring", "--nodes", "a,b,c", "--provider", "claude", "--laps", "3"]);
  assert.deepEqual(presetArgs({ shape: "review", nodes: "ignored", force: true }).args, ["network", "init", "--preset", "review", "--force"]);
  assert.match(presetArgs({ shape: "pipeline", nodes: "a" }).problem ?? "", /at least two/);
  assert.match(presetArgs({ shape: "pipeline", nodes: "a,a" }).problem ?? "", /own name/);
  assert.match(presetArgs({ shape: "ring", nodes: "a,b", laps: "0" }).problem ?? "", /Laps/);
  assert.match(presetArgs({ shape: "star" }).problem ?? "", /Choose a shape/);
});

test("a node edit sends only what changed", () => {
  const build = topology.nodes.find((node) => node.id === "build")!;
  assert.deepEqual(nodeArgs("set", "build", { role: build.role, provider: "codex", ops: build.operations.join(", "), read: "src/**", write: "", subscribes: build.subscribes.join(","), activation: build.activation }, build),
    ["network", "node", "set", "build", "--provider", "codex", "--read", "src/**"]);
  assert.deepEqual(nodeArgs("set", "build", { write: "" }, { ...build, write_scopes: ["src/**"] }).slice(4, 6), ["--write", ""]);
  assert.deepEqual(nodeArgs("add", "lint", { role: "checker", write: "" }), ["network", "node", "add", "lint", "--role", "checker"]);
  assert.deepEqual(nodeArgs("remove", "lint"), ["network", "node", "remove", "lint"]);
  assert.equal(idProblem("build", topology.nodes.map((node) => node.id)), "'build' is already used.");
  assert.match(idProblem("has space") ?? "", /letters, digits/);
});

test("an edge edit carries its bound, delivery and result edge", () => {
  assert.deepEqual(edgeArgs("add", "e-check-plan", { from: "check", to: "plan", kinds: "work.request, context", bound: "2", counts: "*", delivery: "hold", withResults: true }).args,
    ["network", "edge", "add", "e-check-plan", "--from", "check", "--to", "plan", "--kinds", "work.request,context", "--bound", "2", "--counts", "*", "--delivery", "hold", "--with-results"]);
  const edge = topology.edges.find((item) => item.id === "e-build-check")!;
  assert.deepEqual(edgeArgs("set", edge.id, { delivery: "hold" }, edge).args, ["network", "edge", "set", "e-build-check", "--delivery", "hold"]);
  assert.deepEqual(edgeArgs("set", edge.id, { delivery: "auto" }, edge).args, ["network", "edge", "set", "e-build-check"]);
  const bounded = { ...edge, bound: { max_iterations: 2, counts_verdict: "fail" } };
  assert.deepEqual(edgeArgs("set", edge.id, { bound: "" }, bounded).args, ["network", "edge", "set", "e-build-check", "--no-bound"]);
  assert.match(edgeArgs("add", "x", { from: "a" }).problem ?? "", /sender/);
  assert.match(edgeArgs("add", "x", { from: "a", to: "b", bound: "-1" }).problem ?? "", /whole number/);
});

test("joins, limits and switches become their commands", () => {
  assert.deepEqual(joinArgs("add", "j-check", { node: "check", from: "plan, build", mode: "all", verdict: "pass" }), ["network", "join", "add", "j-check", "--node", "check", "--from", "plan,build", "--mode", "all", "--verdict", "pass"]);
  assert.deepEqual(limitsArgs({ maxHops: "30", completesOn: "check" }).args, ["network", "limits", "--max-hops", "30", "--completes-on", "check"]);
  assert.match(limitsArgs({}).problem ?? "", /at least one/);
  assert.match(limitsArgs({ deadline: "1.5" }).problem ?? "", /whole number/);
  assert.deepEqual(switchArgs("build", "claude-haiku-5-5", "cheaper"), ["agent", "switch", "build", "--model", "claude-haiku-5-5", "--reason", "cheaper"]);
  assert.deepEqual(switchArgs("build", "", "back", "codex"), ["agent", "switch", "build", "--default", "--provider", "codex", "--reason", "back"]);
});

test("delivery controls are typed for an admin's terminal, never run by the panel", () => {
  assert.equal(deliveryLine("release", "m-2", "checked it's fine"), "message release m-2 --reason 'checked its fine'");
  assert.equal(deliveryLine("redirect", "m-2", "wrong node", "plan"), "message redirect m-2 --to plan --reason 'wrong node'");
  assert.equal(deliveryLine("edge_hold", "e-build-check", "check first"), "network edge hold e-build-check --reason 'check first'");
});

test("the drawing marks the working node, the held node and the held edge from Crane's live view", () => {
  const models = Object.fromEntries(adapters.map((row) => [row.node, row.model]));
  const drawn = drawing(topology, live, models);
  const byId = Object.fromEntries(drawn.nodes.map((node) => [node.id, node]));
  assert.equal(byId.build.tone, "busy");
  assert.match(byId.build.sub, /^claude\/claude-sonnet-5-5 · working/);
  assert.equal(byId.check.tone, "attention");
  assert.equal(byId.plan.tone, "ok");
  const kinds = Object.fromEntries(drawn.edges.map((edge) => [edge.id, edge.kind]));
  assert.equal(kinds["e-build-check"], "held");
  assert.equal(kinds["e-plan-build"], "busy");
  assert.equal(drawn.edges.length, topology.edges.length);
  assert.match(liveLines(live)[0], /^run-1 \(MER-200\) running · at build · hops 2\/24/);
  assert.equal(drawing(topology).nodes.every((node) => node.tone === "ok"), true);
});
