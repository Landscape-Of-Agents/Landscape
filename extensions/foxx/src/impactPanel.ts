// The Change impact panel: a non-blocking view beside the editor of what an edit, the staged diff,
// the working tree, or a symbol may affect, from 'crane impact --format json'.
//   Summary   at most five lines (Changed / Upstream / Downstream / Risk / Gap / Verify), with the
//             state (unsaved, staged, committed, hypothetical), the revisions, and the coverage.
//   Why?      the groups Callers and consumers, Dependencies and effects, Contracts and tests, and
//             Coverage gaps: three entries each and the count of the rest ("Show all" lists them).
//   Path      a finding's path as a list (and, on request, as a small graph), cycles said once,
//             with a link back to the diff.
//   Actions   Open affected code, Run approved tests (only Flow tests with a registered runner,
//             typed into a terminal the person sees), Copy summary, and Refresh.
// A newer request supersedes an older one: the older Crane process is stopped and its answer
// dropped. The panel keeps the keyboard in the editor. It decides nothing, grants nothing, and
// never shows a suggested test as passed.

import { CraneResult } from "./core/crane";
import { affectedPlaces, approvedRunners, copyText, Generations, groups, headline, ImpactLocation, ImpactReport, ImpactTarget, impactArgs, pathList, stateLabel } from "./core/impact";
import { WorkbenchHost, WorkbenchPage } from "./workbench";

/** The panel's view type. */
export const IMPACT_PANEL = "foxx.impactPanel";

/** What the panel needs from the editor. */
export interface ImpactDeps {
  /** Run Crane in a repository folder; the signal stops it (undefined when Crane cannot run). */
  crane(folder: string, args: string[], signal: AbortSignal): Promise<CraneResult | undefined>;
  /** The current text of an open document, or undefined when it is closed. */
  buffer(file: string): string | undefined;
  /** Write text to a temporary file outside the repository; dispose removes it. */
  scratch(name: string, text: string): { file: string; dispose(): void };
  /** Open a place in the editor. */
  open(folder: string, location: ImpactLocation): Promise<void>;
  /** Show the change of a file as a diff (staged or working). */
  diff(folder: string, path: string, staged: boolean): Promise<void>;
  /** Ask to choose one place (undefined when cancelled). */
  pick(items: { label: string; detail: string; location: ImpactLocation }[]): Promise<ImpactLocation | undefined>;
  /** Put text on the clipboard. */
  copy(text: string): Promise<void>;
  /** Run a Crane command line (after the executable) in a terminal the person sees. */
  terminal(line: string): void;
  /** Ask the person to confirm. */
  confirm(title: string, detail: string, button: string): Promise<boolean>;
  /** Tell the open panel to show the new state. */
  changed(): void;
}

/** What is analyzed: the target and the repository folder (an unsaved buffer is re-read each time). */
export interface ImpactRequest {
  folder: string;
  target: { kind: "symbol"; file: string; line: number } | { kind: "changes"; file?: string } | { kind: "staged" } | { kind: "range"; base: string; head: string };
}

/**
 * The extension side of change impact: one request at a time, the newest winning.
 */
export class ImpactSession {
  private request?: ImpactRequest;
  private report?: ImpactReport;
  private problem?: string;
  private readonly generations = new Generations();
  /** Answers dropped because a newer request superseded them. */
  private superseded = 0;

  /**
   * @param deps the editor side
   */
  constructor(private readonly deps: ImpactDeps) {}

  /** The current request, if any. */
  get current(): ImpactRequest | undefined {
    return this.request;
  }

  /**
   * Analyze a request, superseding (and stopping) any older one.
   * @param request what to analyze; the last one when omitted
   */
  async analyze(request?: ImpactRequest): Promise<void> {
    if (request) this.request = request;
    const asked = this.request;
    if (!asked) return;
    const { id, signal } = this.generations.start();
    this.deps.changed();
    let scratch: { file: string; dispose(): void } | undefined;
    let target: ImpactTarget;
    switch (asked.target.kind) {
      case "symbol":
        target = { kind: "symbol", path: asked.target.file, line: asked.target.line };
        break;
      case "changes": {
        const text = asked.target.file ? this.deps.buffer(asked.target.file) : undefined;
        if (asked.target.file && text !== undefined) {
          scratch = this.deps.scratch("buffer.txt", text);
          target = { kind: "unsaved", path: asked.target.file, contentFile: scratch.file };
        } else {
          target = { kind: "worktree" };
        }
        break;
      }
      case "staged":
        target = { kind: "staged" };
        break;
      case "range":
        target = { kind: "range", base: asked.target.base, head: asked.target.head };
        break;
    }
    const requestTime = BigInt(Date.now()) * 1_000_000n;
    let result: CraneResult | undefined;
    try {
      result = await this.deps.crane(asked.folder, impactArgs(target, requestTime), signal);
    } finally {
      scratch?.dispose();
    }
    if (!this.generations.finish(id)) {
      this.superseded += 1;
      return;
    }
    if (!result) {
      this.problem = "Crane cannot run here. Check 'Landscape: Show Output' for why.";
    } else if (result.code === 130) {
      return;
    } else {
      try {
        const envelope = JSON.parse(result.stdout) as { status: string; summary: string; data?: ImpactReport | { error?: string } };
        if (envelope.status === "ok" && envelope.data && "schema" in envelope.data) {
          this.report = envelope.data;
          this.problem = undefined;
        } else {
          this.problem = envelope.summary;
        }
      } catch {
        this.problem = (result.stderr || result.stdout).trim().replace(/^crane: /, "") || "Crane printed no result.";
      }
    }
    this.deps.changed();
  }

  /** What the page shows. */
  state(): Record<string, unknown> {
    const report = this.report;
    const allGroups = report ? groups(report, Infinity) : [];
    const paths: Record<string, string[]> = {};
    if (report) for (const finding of [...report.upstream, ...report.downstream, ...report.contracts]) paths[finding.id] = pathList(finding);
    return {
      busy: this.generations.busy,
      problem: this.problem,
      superseded: this.superseded,
      report: report ?? null,
      headline: report ? headline(report) : "",
      stateLabel: report ? stateLabel(report) : "",
      groups: allGroups,
      paths,
      runners: report ? approvedRunners(report) : [],
      places: report ? affectedPlaces(report).length : 0,
    };
  }

  /**
   * Run a page action.
   * @param op action
   * @param values its values
   * @returns result
   */
  async run(op: string, values: Record<string, unknown>): Promise<{ ok: boolean; message: string; cancelled?: boolean }> {
    const report = this.report;
    const folder = this.request?.folder;
    if (!report || !folder) return { ok: false, message: "Preview impact first." };
    switch (op) {
      case "open": {
        const location = values.location as ImpactLocation | undefined;
        if (!location || typeof location.path !== "string") return { ok: false, message: "Nothing to open." };
        await this.deps.open(folder, location);
        return { ok: true, message: `Opened ${location.path}:${location.start_line}.` };
      }
      case "openAffected": {
        const places = affectedPlaces(report);
        if (!places.length) return { ok: false, message: "No affected code is located in this report." };
        const location = await this.deps.pick(places);
        if (!location) return { ok: false, cancelled: true, message: "Cancelled." };
        await this.deps.open(folder, location);
        return { ok: true, message: `Opened ${location.path}:${location.start_line}.` };
      }
      case "diff": {
        const changed = report.changed[0];
        const location = changed?.new ?? changed?.old;
        if (!location) return { ok: false, message: "This report has no changed file." };
        await this.deps.diff(folder, location.path, report.candidate.kind === "index");
        return { ok: true, message: `Back to the change in ${location.path}.` };
      }
      case "copy": {
        await this.deps.copy(copyText(report));
        return { ok: true, message: "Copied the summary (no evidence ids; suggested tests are marked as not run)." };
      }
      case "runTests": {
        const runners = approvedRunners(report);
        if (!runners.length) return { ok: false, message: "No recommended test has a registered runner; run them with the project's own test command." };
        const detail = ["Runs each approved Flow test through 'crane flow tests run' in a terminal you see:", ...runners.map((runner) => `  crane ${runner}`), "", "Suggested tests without a runner are not run, and none is marked as passed here."].join("\n");
        if (!(await this.deps.confirm("Run the approved tests?", detail, "Run in terminal"))) return { ok: false, cancelled: true, message: "Cancelled. Nothing ran." };
        for (const runner of runners) this.deps.terminal(runner);
        return { ok: true, message: `Started ${runners.length} runner(s) in the terminal; their results are Crane's, not this panel's.` };
      }
      default:
        return { ok: false, message: `Unknown action ${op}.` };
    }
  }
}

/**
 * The workbench host of the Change impact panel.
 * @param session the impact session
 * @returns host
 */
export function impactHost(session: ImpactSession): WorkbenchHost {
  return {
    async state(refresh) {
      if (refresh) await session.analyze();
      return session.state();
    },
    run: (op, values) => session.run(op, values),
  };
}

/** The Change impact page. */
export const IMPACT_PAGE: WorkbenchPage = {
  viewType: IMPACT_PANEL,
  title: "Change impact",
  styles: `
.lines { display: grid; grid-template-columns: max-content 1fr; gap: 4px 12px; margin: 0; }
.lines dt { font-weight: 700; color: var(--muted); font-size: 12px; }
.lines dd { margin: 0; }
.lines dd .ev { margin-left: 6px; }
.head-line { font-family: var(--mono); font-size: 11.5px; color: var(--muted); }
.state-chip { display: inline-block; padding: 0 7px; border-radius: 6px; border: 1px solid var(--line); font-size: 11px; font-weight: 600; }
.state-chip.partial { color: var(--warn); border-color: var(--warn); }
.group h4 { margin: 10px 0 4px; font-size: 12px; }
.group ul { margin: 0; padding-left: 18px; }
.group li { margin: 2px 0; }
.group .detail { color: var(--muted); font-size: 11.5px; }
.pathbox { border-left: 3px solid var(--fox); padding: 4px 10px; margin: 6px 0 8px; }
.pathbox ol { margin: 0; padding-left: 18px; }
svg.chain { width: 100%; height: 70px; }
svg.chain rect { fill: var(--raised); stroke: var(--line); }
svg.chain text { fill: var(--fg); font-size: 11px; }
svg.chain line { stroke: var(--fox); stroke-width: 1.5; }
`,
  body: `<div class="shell">
<header class="top"><span class="mark" aria-hidden="true">◎</span><div class="grow"><b>Change impact</b><div class="head-line" id="headline">Preview impact from the editor's Landscape menu.</div></div>
<span id="busy" class="small muted" aria-live="polite"></span>
<button class="btn" id="refresh" title="Analyze again">Refresh</button></header>
<div id="notice" aria-live="polite"></div>
<div id="problem"></div>
<section class="card"><div class="body"><dl class="lines" id="lines"></dl>
<div class="row" style="margin-top:10px">
<button class="btn" id="why" aria-expanded="false" aria-controls="whybox">Why?</button>
<button class="btn" id="affected">Open affected code</button>
<button class="btn" id="tests" hidden>Run approved tests</button>
<button class="btn" id="copy">Copy summary</button>
<button class="btn" id="diff">Back to the diff</button>
</div></div></section>
<section class="card" id="whybox" hidden><div class="body" id="groups"></div></section>
</div>`,
  script: `
let current = null;
let expanded = {};
let openPath = null;
let graphPath = false;
const evLinks = (ids) => (ids || []).length ? '<span class="ev small muted">' + ids.map((id) => '<button class="chip-btn" data-ev="' + esc(id) + '" title="Evidence ' + esc(id) + '">' + esc(id) + "</button>").join(" ") + "</span>" : "";

function chain(lines) {
  const names = lines.filter((line) => !line.startsWith("A cycle") && !/other path/.test(line)).map((line) => line.split(": the change")[0].replace(/^(.* )?(\\S+)( at .*)?$/, (all, verb, name) => name));
  const width = 130, gap = 26;
  let svg = '<svg class="chain" role="img" aria-label="' + esc(names.join(" to ")) + '" viewBox="0 0 ' + (names.length * (width + gap)) + ' 60">';
  names.forEach((name, index) => {
    const x = index * (width + gap);
    if (index > 0) svg += '<line x1="' + (x - gap) + '" y1="30" x2="' + x + '" y2="30"/>';
    svg += '<rect x="' + x + '" y="14" rx="6" width="' + width + '" height="32"/><text x="' + (x + 8) + '" y="34">' + esc(name.length > 19 ? name.slice(0, 18) + "…" : name) + "</text>";
  });
  return svg + "</svg>";
}

function onState(state) {
  current = state;
  $("busy").textContent = state.busy ? "Analyzing…" : (state.superseded ? state.superseded + " outdated result(s) dropped" : "");
  $("problem").innerHTML = state.problem ? '<div class="banner bad" role="alert"><span class="icon" aria-hidden="true">⚠</span><div class="grow"><b>' + esc(state.problem) + "</b></div></div>" : "";
  const report = state.report;
  if (!report) { $("lines").innerHTML = '<p class="empty-note">No impact yet. Use Landscape → Preview impact on a symbol, your changes, or the staged diff.</p>'; return; }
  $("headline").innerHTML = '<span class="state-chip ' + (report.coverage.status === "partial" ? "partial" : "") + '">' + esc(state.stateLabel) + "</span> " + esc(state.headline) + " · report " + esc(report.id);
  $("lines").innerHTML = report.summary.map((line) => "<dt>" + esc(line.label) + "</dt><dd>" + esc(line.text) + evLinks(line.evidence) + "</dd>").join("");
  $("tests").hidden = !state.runners.length;
  $("affected").disabled = !state.places;
  $("diff").disabled = report.subject.hypothetical || !report.changed.length;
  drawGroups();
}

function drawGroups() {
  if (!current || !current.report) return;
  $("groups").innerHTML = current.groups.map((group, index) => {
    const shown = expanded[index] ? group.entries : group.entries.slice(0, 3);
    const items = shown.map((entry) => {
      const where = entry.location ? '<button class="chip-btn" data-open="' + esc(JSON.stringify(entry.location)) + '">' + esc(entry.location.path + ":" + entry.location.start_line) + "</button>" : "";
      const pathButton = entry.finding && entry.finding.path.length > 1 ? ' <button class="chip-btn" data-path="' + esc(entry.id) + '" aria-expanded="' + (openPath === entry.id) + '">Path</button>' : "";
      let box = "";
      if (openPath === entry.id) {
        const lines = current.paths[entry.id] || [];
        box = '<div class="pathbox"><ol>' + lines.map((line) => "<li>" + esc(line) + "</li>").join("") + "</ol>" + (graphPath ? chain(lines) : "") +
          '<div class="row small"><button class="chip-btn" data-graph="1">' + (graphPath ? "Hide graph" : "Show as graph") + '</button><button class="chip-btn" data-back="1">Back to the diff</button></div></div>';
      }
      return "<li><span>" + esc(entry.title) + "</span> " + where + pathButton + '<div class="detail">' + esc(entry.detail) + "</div>" + box + "</li>";
    }).join("");
    const more = group.total > 3 ? '<li><button class="chip-btn" data-more="' + index + '">' + (expanded[index] ? "Show fewer" : group.remainder + " more") + "</button></li>" : "";
    return '<div class="group"><h4>' + esc(group.title) + " (" + group.total + ")</h4>" + (group.total ? "<ul>" + items + more + "</ul>" : '<p class="small muted">None found in analyzed code.</p>') + "</div>";
  }).join("");
}

$("refresh").addEventListener("click", () => vscode.postMessage({ type: "refresh" }));
$("why").addEventListener("click", () => { const box = $("whybox"); box.hidden = !box.hidden; $("why").setAttribute("aria-expanded", String(!box.hidden)); });
$("affected").addEventListener("click", (event) => perform(event.currentTarget, "openAffected", {}));
$("tests").addEventListener("click", (event) => perform(event.currentTarget, "runTests", {}));
$("copy").addEventListener("click", (event) => perform(event.currentTarget, "copy", {}));
$("diff").addEventListener("click", (event) => perform(event.currentTarget, "diff", {}));
document.addEventListener("click", (event) => {
  const open = event.target.closest("[data-open]");
  if (open) { perform(open, "open", { location: JSON.parse(open.dataset.open) }); return; }
  const more = event.target.closest("[data-more]");
  if (more) { expanded[more.dataset.more] = !expanded[more.dataset.more]; drawGroups(); return; }
  const path = event.target.closest("[data-path]");
  if (path) { openPath = openPath === path.dataset.path ? null : path.dataset.path; drawGroups(); return; }
  if (event.target.closest("[data-graph]")) { graphPath = !graphPath; drawGroups(); return; }
  if (event.target.closest("[data-back]")) { perform(null, "diff", {}); return; }
  const ev = event.target.closest("[data-ev]");
  if (ev && current && current.report) {
    const entry = current.report.evidence.find((item) => item.id === ev.dataset.ev);
    if (entry && entry.location) perform(ev, "open", { location: entry.location });
  }
});
vscode.postMessage({ type: "ready" });
`,
};
