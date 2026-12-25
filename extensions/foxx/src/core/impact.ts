// Change impact in the editor, without VS Code: what to ask Crane for a symbol, the open buffer
// (unsaved), the staged diff, or the working tree; which answer is current (a newer request
// supersedes an older one, and the older one is cancelled); the state label (unsaved, staged,
// committed); the "Why?" groups with three entries each and a remainder count; the accessible path
// of a finding; the text Copy summary puts on the clipboard; and the tests a person may run (only
// those with a registered runner). Everything comes from 'crane impact --format json'
// (crane-impact/v1); the editor decides nothing and shows no test as passed.

/** Entries shown per group before "N more". */
export const GROUP_PREVIEW = 3;

/** A place in code. */
export interface ImpactLocation {
  side: string;
  path: string;
  start_line: number;
  end_line: number;
  qualified?: string | null;
}

/** One hop of a path. */
export interface ImpactStep {
  entity: string;
  relation: string;
  location?: ImpactLocation | null;
}

/** An affected entity. */
export interface ImpactFinding {
  id: string;
  group: string;
  relation: string;
  direction: string;
  distance: number;
  entity: string;
  kind: string;
  certainty: string;
  severity: string;
  severity_reason: string;
  location?: ImpactLocation | null;
  path: ImpactStep[];
  alternatives: number;
  evidence: string[];
  gaps: string[];
}

/** A recommended test (never a result). */
export interface ImpactTest {
  id: string;
  name: string;
  location?: ImpactLocation | null;
  source: string;
  reason: string;
  state: string;
  runner?: string | null;
  evidence: string[];
}

/** A coverage gap. */
export interface ImpactGap {
  code: string;
  message: string;
  location?: ImpactLocation | null;
  relevant: boolean;
}

/** One summary line. */
export interface ImpactLine {
  label: string;
  text: string;
  evidence: string[];
}

/** An evidence entry. */
export interface ImpactEvidence {
  id: string;
  kind: string;
  label: string;
  location?: ImpactLocation | null;
  reference?: string | null;
}

/** A pinned side. */
export interface ImpactSide {
  kind: string;
  reference?: string | null;
  revision: string;
  tree: string;
  files: number;
}

/** 'crane impact --format json' data (crane-impact/v1). */
export interface ImpactReport {
  schema: string;
  id: string;
  subject: { kind: string; hypothetical: boolean; viewer: string; analyzer: string; engine: string };
  base: ImpactSide;
  candidate: ImpactSide;
  semantic_change: boolean;
  summary: ImpactLine[];
  changed: { id: string; qualified: string; name: string; change: string; old?: ImpactLocation | null; new?: ImpactLocation | null }[];
  upstream: ImpactFinding[];
  downstream: ImpactFinding[];
  contracts: ImpactFinding[];
  tests: ImpactTest[];
  coverage: { status: string; analyzed_files: number; hops: number; node_budget: number; nodes_visited: number; truncated: boolean; gaps: ImpactGap[] };
  totals: { changed: number; upstream: number; downstream: number; contracts: number; tests: number; gaps: number };
  evidence: ImpactEvidence[];
  requested_at: number;
  elapsed_ms: number;
  cache: string;
}

/** What to analyze. */
export type ImpactTarget =
  | { kind: "symbol"; path: string; line: number }
  | { kind: "unsaved"; path: string; contentFile: string }
  | { kind: "staged" }
  | { kind: "worktree" }
  | { kind: "range"; base: string; head: string };

/**
 * The Crane arguments of an analysis.
 * @param target what to analyze
 * @param requestTime when the request was made (nanoseconds); a later one supersedes it in Crane too
 * @returns arguments after "crane"
 */
export function impactArgs(target: ImpactTarget, requestTime: bigint): string[] {
  const args = ["impact"];
  switch (target.kind) {
    case "symbol":
      args.push("--at", `${target.path}:${target.line}`);
      break;
    case "unsaved":
      args.push("--unsaved", target.path, "--content-file", target.contentFile);
      break;
    case "staged":
      args.push("--staged");
      break;
    case "range":
      args.push("--base", target.base, "--head", target.head);
      break;
    case "worktree":
      break;
  }
  return args.concat(["--request-time", requestTime.toString(), "--format", "json"]);
}

/**
 * Which request is current: each new one supersedes the older ones, whose answers are dropped and
 * whose work is cancelled.
 */
export class Generations {
  private current = 0;
  private readonly controllers = new Map<number, AbortController>();

  /**
   * Start a request, cancelling every older one still running.
   * @returns its number and the signal that stops its work
   */
  start(): { id: number; signal: AbortSignal } {
    for (const controller of this.controllers.values()) controller.abort();
    this.controllers.clear();
    const id = ++this.current;
    const controller = new AbortController();
    this.controllers.set(id, controller);
    return { id, signal: controller.signal };
  }

  /**
   * Finish a request.
   * @param id its number
   * @returns whether its answer is still the one to show
   */
  finish(id: number): boolean {
    this.controllers.delete(id);
    return id === this.current;
  }

  /** Whether a request is running. */
  get busy(): boolean {
    return this.controllers.size > 0;
  }
}

/**
 * The state of the code analyzed, in words (shown beside the revision).
 * @param report report
 * @returns label
 */
export function stateLabel(report: ImpactReport): string {
  if (report.subject.hypothetical) return "Hypothetical (no change)";
  switch (report.candidate.kind) {
    case "unsaved":
      return "Unsaved";
    case "index":
      return "Staged";
    case "commit":
      return "Committed";
    case "worktree":
      return "Saved, not staged";
    case "patch":
      return "Candidate patch";
    default:
      return report.candidate.kind;
  }
}

/**
 * The line beside the summary: revisions, coverage, and the state.
 * @param report report
 * @returns text
 */
export function headline(report: ImpactReport): string {
  const short = (revision: string) => revision.replace(/^[a-z]+:/, "").slice(0, 10);
  const coverage = report.coverage.status === "complete" ? "coverage complete" : `coverage partial (${report.coverage.gaps.filter((gap) => gap.relevant).length} gap(s))`;
  return `${stateLabel(report)} · ${short(report.base.revision)} → ${short(report.candidate.revision)} · ${coverage}`;
}

/** One entry of a Why? group. */
export interface GroupEntry {
  id: string;
  title: string;
  detail: string;
  location?: ImpactLocation | null;
  finding?: ImpactFinding;
}

/** A Why? group. */
export interface Group {
  title: string;
  total: number;
  entries: GroupEntry[];
  remainder: number;
}

/**
 * A finding as a group entry.
 * @param finding finding
 * @returns entry
 */
function entryOf(finding: ImpactFinding): GroupEntry {
  const hops = finding.distance === 1 ? "direct" : `${finding.distance} hops`;
  const extra = [hops, finding.certainty, finding.severity, finding.alternatives ? `${finding.alternatives + 1} paths` : "", ...finding.gaps].filter(Boolean).join(" · ");
  return { id: finding.id, title: finding.relation, detail: extra, location: finding.location, finding };
}

/**
 * The Why? groups: callers and consumers, dependencies and effects, contracts and tests, and
 * coverage gaps, each with up to `preview` entries and the count of the rest.
 * @param report report
 * @param preview entries per group (all with Infinity)
 * @returns groups
 */
export function groups(report: ImpactReport, preview = GROUP_PREVIEW): Group[] {
  const cut = (title: string, all: GroupEntry[]): Group => ({ title, total: all.length, entries: all.slice(0, preview), remainder: Math.max(0, all.length - preview) });
  const contracts = report.contracts.map(entryOf).concat(
    report.tests.map((test) => ({
      id: test.id,
      title: `Test ${test.name}`,
      detail: `${test.source.replace(/_/g, " ")} · ${test.reason} · not run`,
      location: test.location,
    })),
  );
  const gaps = report.coverage.gaps
    .filter((gap) => gap.relevant)
    .map((gap, index) => ({ id: `gap-${index}`, title: gap.code, detail: gap.message, location: gap.location }));
  return [cut("Callers and consumers", report.upstream.map(entryOf)), cut("Dependencies and effects", report.downstream.map(entryOf)), cut("Contracts and tests", contracts), cut("Coverage gaps", gaps)];
}

/**
 * A finding's path as a readable list, from the changed entity outward. A collapsed cycle is
 * said once, and the list ends with the way back to the change.
 * @param finding finding
 * @returns lines
 */
export function pathList(finding: ImpactFinding): string[] {
  // Crane lists the path from the affected entity to the change; each step's relation and place
  // describe the edge to the step after it
  const steps = [...finding.path].reverse();
  const at = (location?: ImpactLocation | null) => (location ? ` at ${location.path}:${location.start_line}` : "");
  const lines = steps.map((step, index) => (index === 0 ? `${step.entity}: the change` : `${steps[index - 1].relation || "reaches"} ${step.entity}${at(steps[index - 1].location)}`));
  if (finding.gaps.some((gap) => gap.includes("cycle"))) lines.push("A cycle continues from here; it is shown once.");
  if (finding.alternatives > 0) lines.push(`${finding.alternatives} other path(s) reach it; the shortest is shown.`);
  return lines;
}

/**
 * The text Copy summary puts on the clipboard: the headline and the lines, without evidence ids.
 * Hidden code is already absent from the report (Crane filters before it writes).
 * @param report report
 * @returns text
 */
export function copyText(report: ImpactReport): string {
  return [headline(report), ...report.summary.map((line) => `${line.label}: ${line.text}`), `Report ${report.id} (${report.schema}); suggested tests have not run.`].join("\n");
}

/**
 * The commands that run recommended tests through a registered runner (none for a suggestion
 * without one); each runs once, whatever number of tests share it.
 * @param report report
 * @returns runner commands after "crane"
 */
export function approvedRunners(report: ImpactReport): string[] {
  const commands = new Set<string>();
  for (const test of report.tests) {
    if (test.runner && /^crane flow tests run [A-Za-z0-9_.-]+( --required)?$/.test(test.runner)) commands.add(test.runner.replace(/^crane /, ""));
  }
  return [...commands];
}

/**
 * The evidence entries behind a summary line or finding.
 * @param report report
 * @param ids evidence ids
 * @returns entries in order
 */
export function evidenceOf(report: ImpactReport, ids: string[]): ImpactEvidence[] {
  return ids.map((id) => report.evidence.find((entry) => entry.id === id)).filter((entry): entry is ImpactEvidence => Boolean(entry));
}

/**
 * The places an "Open affected code" picker offers: changed entities first, then findings by
 * rank, each once.
 * @param report report
 * @returns places with labels
 */
export function affectedPlaces(report: ImpactReport): { label: string; detail: string; location: ImpactLocation }[] {
  const places: { label: string; detail: string; location: ImpactLocation }[] = [];
  const seen = new Set<string>();
  const add = (label: string, detail: string, location?: ImpactLocation | null) => {
    if (!location || location.side === "base") return;
    const key = `${location.path}:${location.start_line}`;
    if (seen.has(key)) return;
    seen.add(key);
    places.push({ label, detail, location });
  };
  for (const changed of report.changed) add(changed.qualified, `changed (${changed.change})`, changed.new ?? changed.old);
  for (const finding of [...report.upstream, ...report.downstream, ...report.contracts]) add(finding.entity, finding.relation, finding.location);
  return places;
}
