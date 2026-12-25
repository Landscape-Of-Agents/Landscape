// Unit tests of the change impact helpers and the panel's session (node --test), against what the
// real Crane printed for the MER-184 merchant fixture (tests/fixtures/impact/merchant):
// impact-sla-clock.json ('crane impact --staged --format json' after EscalationService.canEscalate
// switched from createdAt to updatedAt), impact-partial.json (the same with --node-budget 2), and
// impact-ui-label.json (the working tree after the ticket card's button title changed).

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

import { affectedPlaces, approvedRunners, copyText, Generations, groups, headline, ImpactReport, impactArgs, pathList, stateLabel } from "../core/impact";
import { ImpactDeps, ImpactSession } from "../impactPanel";

/**
 * The raw envelope text Crane printed.
 * @param name file name in src/test/fixtures
 * @returns text
 */
function raw(name: string): string {
  return readFileSync(join(__dirname, "..", "..", "src", "test", "fixtures", name), "utf8");
}

/**
 * The report of an envelope Crane printed.
 * @param name file name in src/test/fixtures
 * @returns report
 */
function report(name: string): ImpactReport {
  return JSON.parse(raw(name)).data as ImpactReport;
}

const clock = report("impact-sla-clock.json");
const partial = report("impact-partial.json");
const label = report("impact-ui-label.json");

test("the arguments name the target, the request time, and JSON", () => {
  assert.deepEqual(impactArgs({ kind: "symbol", path: "/r/src/a.ts", line: 8 }, 5n), ["impact", "--at", "/r/src/a.ts:8", "--request-time", "5", "--format", "json"]);
  assert.deepEqual(impactArgs({ kind: "staged" }, 6n).slice(0, 2), ["impact", "--staged"]);
  assert.deepEqual(impactArgs({ kind: "unsaved", path: "/r/a.ts", contentFile: "/tmp/b" }, 7n).slice(1, 5), ["--unsaved", "/r/a.ts", "--content-file", "/tmp/b"]);
  assert.deepEqual(impactArgs({ kind: "worktree" }, 8n), ["impact", "--request-time", "8", "--format", "json"]);
  assert.deepEqual(impactArgs({ kind: "range", base: "main", head: "HEAD" }, 9n).slice(1, 5), ["--base", "main", "--head", "HEAD"]);
});

test("a newer request supersedes and cancels an older one", () => {
  const generations = new Generations();
  const first = generations.start();
  const second = generations.start();
  assert.equal(first.signal.aborted, true, "the older work is stopped");
  assert.equal(second.signal.aborted, false);
  assert.equal(generations.finish(first.id), false, "the older answer is dropped");
  assert.equal(generations.finish(second.id), true);
  assert.equal(generations.busy, false);
});

test("the state label and headline show what was analyzed and the coverage", () => {
  assert.equal(stateLabel(clock), "Staged");
  assert.equal(stateLabel(label), "Saved, not staged");
  assert.match(headline(clock), /^Staged · \w{10} → \w{10} · coverage complete$/);
  assert.match(headline(partial), /coverage partial \(1 gap\(s\)\)/);
  assert.equal(stateLabel({ ...clock, subject: { ...clock.subject, hypothetical: true } }), "Hypothetical (no change)");
  assert.equal(stateLabel({ ...clock, candidate: { ...clock.candidate, kind: "unsaved" } }), "Unsaved");
  assert.equal(stateLabel({ ...clock, candidate: { ...clock.candidate, kind: "commit" } }), "Committed");
});

test("the five lines stay within the limits and link their evidence", () => {
  for (const each of [clock, partial, label]) {
    assert.ok(each.summary.length <= 5);
    assert.ok(each.summary.map((line) => line.text.split(/\s+/).length + 1).reduce((a, b) => a + b, 0) <= 90);
    for (const line of each.summary) for (const id of line.evidence) assert.ok(each.evidence.some((entry) => entry.id === id), id);
  }
  assert.equal(clock.summary[0].text, "canEscalate now reads updatedAt instead of createdAt.");
  assert.ok(partial.summary.some((line) => line.label === "Gap"), "a partial analysis keeps its gap line");
});

test("Why? has the four groups with three entries and the rest counted", () => {
  const shown = groups(clock);
  assert.deepEqual(shown.map((group) => group.title), ["Callers and consumers", "Dependencies and effects", "Contracts and tests", "Coverage gaps"]);
  for (const group of shown) {
    assert.ok(group.entries.length <= 3);
    assert.equal(group.remainder, Math.max(0, group.total - 3));
  }
  const effects = shown[1];
  assert.ok(effects.total > 3, "the clock change has more than three effects");
  assert.equal(effects.remainder, effects.total - 3);
  assert.equal(groups(clock, Infinity)[1].entries.length, effects.total);
  const tests = shown[2].entries.filter((entry) => entry.title.startsWith("Test "));
  assert.ok(tests.every((entry) => entry.detail.endsWith("not run")), "a suggested test is never shown as passed");
  assert.equal(groups(partial)[3].total, 1);
});

test("a path reads from the change outward and ends at the affected entity", () => {
  const route = clock.upstream.find((finding) => finding.distance === 2)!;
  const lines = pathList(route);
  assert.equal(lines[0], "EscalationService.canEscalate: the change");
  assert.match(lines[1], /^is called by TicketController\.escalate at src\/http\/TicketController\.ts:\d+$/);
  assert.match(lines[lines.length - 1], /POST \/tickets\/\{id\}\/escalate/);
  const cycle = pathList({ ...route, gaps: ["part of a call cycle (collapsed)"], alternatives: 1 });
  assert.ok(cycle.includes("A cycle continues from here; it is shown once."));
  assert.ok(cycle.some((line) => line.startsWith("1 other path(s)")));
});

test("Copy summary has the lines, no evidence ids, and says tests have not run", () => {
  const text = copyText(clock);
  assert.ok(text.includes("Changed: canEscalate now reads updatedAt instead of createdAt."));
  assert.ok(!/ev-\d/.test(text));
  assert.ok(text.includes("suggested tests have not run"));
});

test("only registered Flow runners are offered, each once", () => {
  assert.deepEqual(approvedRunners(clock), [], "no recommended test of the fixture has a runner");
  const withRunner = { ...clock, tests: clock.tests.map((each, index) => ({ ...each, runner: index < 2 ? "crane flow tests run TicketEscalation --required" : null })) };
  assert.deepEqual(approvedRunners(withRunner), ["flow tests run TicketEscalation --required"]);
  const injected = { ...clock, tests: [{ ...clock.tests[0], runner: "crane flow tests run X; rm -rf /" }] };
  assert.deepEqual(approvedRunners(injected), [], "anything but the plain runner is refused");
});

test("Open affected code offers the change first, then findings, each place once, never a base-only place", () => {
  const places = affectedPlaces(clock);
  assert.equal(places[0].label, "EscalationService.canEscalate");
  assert.ok(places.some((place) => place.label === "TicketController.escalate"));
  assert.equal(new Set(places.map((place) => `${place.location.path}:${place.location.start_line}`)).size, places.length);
  assert.ok(places.every((place) => place.location.side !== "base"));
});

/**
 * Editor doubles for the session (test-only).
 * @param answers what Crane answers, in order (a promise resolves when the test says so)
 * @returns deps and what they saw
 */
function doubles(answers: (() => Promise<{ code: number; stdout: string; stderr: string }>)[]) {
  const seen = { args: [] as string[][], copied: [] as string[], terminal: [] as string[], scratch: [] as string[], disposed: 0, changed: 0 };
  let call = 0;
  const deps: ImpactDeps = {
    crane: async (_folder, args) => {
      seen.args.push(args);
      return answers[call++]();
    },
    buffer: (file) => (file === "/r/src/ui/TicketCard.tsx" ? "edited" : undefined),
    scratch: (_name, text) => {
      seen.scratch.push(text);
      return { file: "/tmp/buffer.txt", dispose: () => (seen.disposed += 1) };
    },
    open: async () => undefined,
    diff: async () => undefined,
    pick: async (items) => items[0]?.location,
    copy: async (text) => void seen.copied.push(text),
    terminal: (line) => void seen.terminal.push(line),
    confirm: async () => true,
    changed: () => void (seen.changed += 1),
  };
  return { deps, seen };
}

test("the session sends the unsaved buffer, drops a superseded answer, and copies the newest", async () => {
  let release: () => void = () => undefined;
  const slow = new Promise<void>((resolve) => (release = resolve));
  const { deps, seen } = doubles([
    async () => {
      await slow;
      return { code: 0, stdout: raw("impact-ui-label.json"), stderr: "" };
    },
    async () => ({ code: 0, stdout: raw("impact-sla-clock.json"), stderr: "" }),
  ]);
  const session = new ImpactSession(deps);
  const older = session.analyze({ folder: "/r", target: { kind: "changes", file: "/r/src/ui/TicketCard.tsx" } });
  const newer = session.analyze({ folder: "/r", target: { kind: "staged" } });
  await newer;
  release();
  await older;
  assert.deepEqual(seen.args[0].slice(0, 5), ["impact", "--unsaved", "/r/src/ui/TicketCard.tsx", "--content-file", "/tmp/buffer.txt"]);
  assert.deepEqual(seen.scratch, ["edited"]);
  assert.equal(seen.disposed, 1, "the buffer copy is removed");
  const state = session.state() as { report: ImpactReport; superseded: number; busy: boolean };
  assert.equal(state.report.id, clock.id, "the older answer, finishing last, did not replace the newer");
  assert.equal(state.superseded, 1);
  assert.equal(state.busy, false);
  const copied = await session.run("copy", {});
  assert.equal(copied.ok, true);
  assert.ok(seen.copied[0].startsWith("Staged · "));
  const tests = await session.run("runTests", {});
  assert.equal(tests.ok, false, "no runner: nothing runs");
  assert.deepEqual(seen.terminal, []);
});

test("a refusal from Crane is shown in its words and keeps no stale report", async () => {
  const refusal = JSON.stringify({ status: "unresolved", summary: "REVISION_NOT_FOUND: 'nope' is not a revision", data: { error: "REVISION_NOT_FOUND" } });
  const { deps } = doubles([async () => ({ code: 5, stdout: refusal, stderr: "" })]);
  const session = new ImpactSession(deps);
  await session.analyze({ folder: "/r", target: { kind: "range", base: "nope", head: "HEAD" } });
  const state = session.state() as { problem: string; report: unknown };
  assert.match(state.problem, /REVISION_NOT_FOUND/);
  assert.equal(state.report, null);
  assert.equal((await session.run("copy", {})).ok, false);
});
