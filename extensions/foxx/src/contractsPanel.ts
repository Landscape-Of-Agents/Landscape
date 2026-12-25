// The Flow Contracts panel: state a property of a Flow path, check it against the current code,
// and see what the gate would say.
//   Contracts  the signed contracts and the drafts on this machine ('crane flow contract list'),
//              their rules, and the last result of each rule with whether it is still current.
//   Author     the sentence builder: pick a Flow, a template, the check and its subject keys from
//              the functions Crane found in scope ('crane flow contract symbols'); each rule reads
//              back as a sentence. Unsupported conditions are explained under the field. Compose
//              turns it into AgentScript ('crane flow contract compose'); Advanced shows and edits
//              the AgentScript itself. Save draft stores it locally ('add'); a draft has no
//              authority.
//   Try        'crane flow contract simulate NAME --draft [--tests]': the violations and gaps of
//              the current code under the draft, labelled as a preview.
//   Publish    'crane flow contract diff NAME': the rule changes (and whether one weakens the
//              policy), the affected paths, the approver and the signature status. Approving signs
//              with the admin key, so it is typed into a terminal; this panel signs nothing.
//   Results    'crane flow contract explain': the last verification on this machine, marked stale
//              when the code or the policy changed since. A stale result is never shown as a pass.
// Crane is the authority for every step; refusals show in plain words with their reasons.

import { composeSpec, ComposeHead, ComposeRule, ContractReport, ExplainData, sentence } from "./core/contracts";
import { succeeded } from "./core/bricks";
import { call, CANCELLED, PanelDeps, refused, scratch, showMarkdown, WorkbenchHost, WorkbenchPage } from "./workbench";

/** The panel's view type. */
export const CONTRACTS_PANEL = "foxx.contractsPanel";

/** One row of 'crane flow contract list'. */
interface ListRow {
  name: string;
  flow: string;
  state: "active" | "retired" | "draft";
  active?: number | null;
  versions?: number;
  policy_version?: string | null;
  rules: number;
  scope?: string[];
  path?: string;
  syntax_errors?: number;
}

/** What the panel needs besides Crane. */
export interface ContractsPanelDeps extends PanelDeps {
  /** Type a Crane command line (after the executable) into a terminal the person sees; with run, also press Enter. */
  terminal(line: string, run: boolean): void;
  /** Open a repository-relative file at a 1-based line. */
  open(file: string, line: number): Promise<void>;
  /** Recompute the contract diagnostics in the editor. */
  diagnostics(): Promise<void>;
}

/**
 * Read a text value the page sent.
 * @param value value
 * @returns text ("" when absent)
 */
const text = (value: unknown): string => (typeof value === "string" ? value.trim() : "");

/**
 * Quote a value for the terminal (single quotes, which the value may not contain).
 * @param value text
 * @returns quoted
 */
function quote(value: string): string {
  return `'${value.replace(/'/g, "")}'`;
}

/**
 * A contract name the page sent, checked before it reaches a command line.
 * @param value value
 * @returns name, or undefined
 */
function nameOf(value: unknown): string | undefined {
  const name = text(value);
  return /^[A-Za-z][\w]*$/.test(name) ? name : undefined;
}

/**
 * The extension side of the Flow Contracts panel.
 * @param deps the rest of Landscape
 * @returns host
 */
export function contractsHost(deps: ContractsPanelDeps): WorkbenchHost {
  return {
    async state() {
      const listed = await call<{ contracts?: ListRow[]; policy_digest?: string }>(deps, ["flow", "contract", "list"]);
      const templates = await call<{ templates?: unknown[]; stages?: string[]; unsupported?: string[] }>(deps, ["flow", "contract", "templates"]);
      const explained = await call<ExplainData>(deps, ["flow", "contract", "explain"]);
      const explain = explained.envelope && explained.envelope.data && Array.isArray(explained.envelope.data.results) ? explained.envelope.data : null;
      return {
        problem: !listed.envelope ? listed.error : listed.envelope && !succeeded(listed.envelope.status) ? listed.envelope.summary : undefined,
        contracts: listed.envelope?.data?.contracts ?? [],
        templates: templates.envelope?.data?.templates ?? [],
        unsupported: templates.envelope?.data?.unsupported ?? [],
        flows: deps.targets().filter((target) => target.kind === "flow").map((target) => target.id),
        explain,
        explainNote: explain ? undefined : explained.envelope?.summary ?? explained.error,
      };
    },

    async run(op, values, progress, dialogs) {
      switch (op) {
        case "load:symbols": {
          const scope = text(values.scope);
          if (!scope) return { ok: false, message: "Give the scope first (src/tickets/**); the symbols come from the files in it." };
          const result = await call<{ symbols?: unknown[]; files?: string[] }>(deps, ["flow", "contract", "symbols", "--scope", scope]);
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          return succeeded(result.envelope.status) ? { ok: true, message: result.envelope.summary, data: result.envelope.data } : refused(result.envelope);
        }
        case "compose": {
          const head = (values.head ?? {}) as ComposeHead;
          const rules = (Array.isArray(values.rules) ? values.rules : []) as ComposeRule[];
          const built = composeSpec(head, rules);
          if (!built.spec) return { ok: false, message: "Check the highlighted fields.", fields: built.problems };
          // The spec goes through a file outside the repository: no quoting of AgentScript on a command line
          const file = scratch("contract.json", JSON.stringify(built.spec));
          try {
            progress("Composing AgentScript and checking it against the code");
            const result = await call<{ source?: string; diagnostics?: unknown[]; valid?: boolean; policy_version?: string }>(deps, ["flow", "contract", "compose", "--json", `@${file.file}`]);
            if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
            if (!succeeded(result.envelope.status)) return refused(result.envelope);
            return { ok: true, message: result.envelope.summary, data: result.envelope.data };
          } finally {
            file.dispose();
          }
        }
        case "load:validate": {
          const source = typeof values.source === "string" ? values.source : "";
          const result = await call<{ diagnostics?: unknown[]; valid?: boolean }>(deps, ["flow", "contract", "validate", "--text", source]);
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          return { ok: succeeded(result.envelope.status), message: result.envelope.summary, data: result.envelope.data };
        }
        case "save": {
          const source = typeof values.source === "string" ? values.source : "";
          if (!source.trim()) return { ok: false, message: "There is no AgentScript to save. Compose it, or write it under Advanced." };
          const result = await call<{ name?: string; path?: string; diagnostics?: unknown[]; valid?: boolean }>(deps, ["flow", "contract", "add", "--text", source]);
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          if (!succeeded(result.envelope.status)) return refused(result.envelope, result.envelope.data?.diagnostics);
          deps.record("FOXX_CONTRACT_DRAFT", { command: result.envelope.command, status: result.envelope.status.toUpperCase(), statement: result.envelope.summary });
          return { ok: true, message: `${result.envelope.summary}. A draft has no authority until an admin approves it.`, data: result.envelope.data };
        }
        case "try": {
          const name = nameOf(values.name);
          if (!name) return { ok: false, message: "Save the draft first; Try runs it by name." };
          const args = ["flow", "contract", "simulate", name, "--draft"];
          if (values.tests === true) args.push("--tests");
          progress(values.tests === true ? `Checking ${name} against the current code and running its tests in an isolated copy` : `Checking ${name} against the current code`);
          const result = await call<{ report?: ContractReport; diagnostics?: unknown[] }>(deps, args);
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          if (!result.envelope.data?.report) return refused(result.envelope, result.envelope.data?.diagnostics);
          return { ok: true, message: `Preview only, no authority: ${result.envelope.summary}`, data: result.envelope.data.report };
        }
        case "load:diff": {
          const name = nameOf(values.name);
          if (!name) return { ok: false, message: "Pick a draft." };
          const result = await call(deps, ["flow", "contract", "diff", name]);
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          return succeeded(result.envelope.status) ? { ok: true, message: result.envelope.summary, data: result.envelope.data } : refused(result.envelope);
        }
        case "approve": {
          const name = nameOf(values.name);
          if (!name) return { ok: false, message: "Pick a draft." };
          const diff = await call<{ policy_version?: string; valid?: boolean; diagnostics?: { code: string; severity: string; message: string }[] }>(deps, ["flow", "contract", "diff", name]);
          if (!diff.envelope) return { ok: false, message: diff.error ?? "Crane printed no result." };
          const version = diff.envelope.data?.policy_version;
          if (!version) return refused(diff.envelope);
          if (diff.envelope.data?.valid === false) return { ok: false, message: "The draft does not validate; fix it before approving.", problems: (diff.envelope.data.diagnostics ?? []).filter((item) => item.severity === "error").map((item) => `${item.code}: ${item.message}`) };
          const reason = await dialogs.reason(`Why activate ${name} at ${version}?`);
          if (!reason) return CANCELLED;
          deps.terminal(`flow contract approve ${name} --confirm ${version} --reason ${quote(reason)}`, false);
          return { ok: true, message: `'crane flow contract approve ${name} --confirm ${version}' is typed in the terminal: an admin presses Enter there and gives the key's passphrase. This panel signs nothing.` };
        }
        case "show": {
          const name = nameOf(values.name);
          if (!name) return { ok: false, message: "Pick a contract." };
          const args = ["flow", "contract", "show", name, "--format", "text"];
          if (values.draft === true) args.push("--draft");
          const result = await deps.crane(args);
          if (!result) return { ok: false, message: "Crane is not set up in this folder." };
          await showMarkdown([`# ${name}${values.draft === true ? " (draft, no authority)" : ""}`, "", "```", (result.stdout || result.stderr).trim(), "```"].join("\n"));
          return { ok: true, message: "Opened the contract beside the panel." };
        }
        case "open": {
          const file = text(values.file);
          if (!file || file.includes("..")) return { ok: false, message: "That step has no file in the repository." };
          await deps.open(file, Number(values.line) || 1);
          return { ok: true, message: `Opened ${file}:${Number(values.line) || 1}.` };
        }
        case "tests": {
          const name = nameOf(values.name);
          if (!name) return { ok: false, message: "Pick a contract." };
          deps.terminal(`flow contract verify ${name} --tests`, true);
          return { ok: true, message: `Running 'crane flow contract verify ${name} --tests' in the terminal; the tests run in an isolated copy. Refresh when it finishes.` };
        }
        case "review": {
          const rule = text(values.rule);
          if (!/^[A-Za-z][\w-]*$/.test(rule)) return { ok: false, message: "Pick a rule." };
          const args = ["flow", "contract", "explain", rule, "--request-review"];
          const revision = text(values.revision);
          if (/^[0-9a-f]{7,40}$/.test(revision)) args.push("--revision", revision);
          const result = await call<{ review_request?: string }>(deps, args);
          if (!result.envelope) return { ok: false, message: result.error ?? "Crane printed no result." };
          const request = result.envelope.data?.review_request;
          if (!request) return refused(result.envelope);
          await showMarkdown(["# Owner review request", "", "Copy this into the pull request or send it to the contract's owner. Requesting review grants nothing; only an admin can sign off or sign an exception.", "", "```", request.trim(), "```"].join("\n"));
          return { ok: true, message: "Opened the review request beside the panel." };
        }
        case "diagnostics": {
          await deps.diagnostics();
          return { ok: true, message: "Recomputed the contract diagnostics from the last result." };
        }
        case "load:preview": {
          const rule = (values.rule ?? {}) as ComposeRule;
          return { ok: true, message: "", data: sentence(rule, text(values.protect)) };
        }
        default:
          return { ok: false, message: `Unknown operation '${op}'.` };
      }
    },
  };
}

/** The page of the Flow Contracts panel. */
export const CONTRACTS_PAGE: WorkbenchPage = {
  viewType: CONTRACTS_PANEL,
  title: "Landscape Flow Contracts",
  styles: `
table.list { width: 100%; border-collapse: collapse; font-size: 12px; }
table.list th, table.list td { text-align: left; padding: 4px 6px; border-bottom: 1px solid var(--line); vertical-align: top; }
.outcome { display: inline-block; padding: 0 6px; border-radius: 6px; font-size: 11px; border: 1px solid var(--line); white-space: nowrap; }
.outcome.bad { color: var(--bad); border-color: var(--bad); }
.outcome.warn { color: var(--warn); border-color: var(--warn); }
.outcome.ok { color: var(--ok); border-color: var(--ok); }
.outcome.muted { color: var(--muted); }
.rule-card { border: 1px solid var(--line); border-radius: 8px; padding: 8px 10px; margin-bottom: 8px; background: var(--bg); }
.rule-card .sentence { font-size: 12px; margin-top: 4px; }
.path { margin: 6px 0 0 0; padding-left: 18px; font-size: 12px; }
.path li { margin: 1px 0; }
.path button.linkish { background: none; border: 0; padding: 0; color: var(--vscode-textLink-foreground); cursor: pointer; font-family: var(--mono); font-size: 11.5px; }
textarea.code { width: 100%; min-height: 220px; font-family: var(--mono); font-size: 12px; background: var(--bg); border: 1px solid var(--line); border-radius: 6px; padding: 8px; }
.stale { border: 1px solid var(--warn); border-radius: 8px; padding: 6px 10px; margin-bottom: 8px; }
.preview-tag { font-weight: 600; color: var(--warn); }
`,
  body: `<div class="shell">
<header class="top"><span class="mark" aria-hidden="true">§</span><div class="grow"><b>Flow contracts</b><div class="muted small" id="summary">Loading…</div></div>
<button class="btn" id="recompute" title="Underline the last result's failures in the editor">Show in editor</button>
<button class="btn" id="refresh" title="Ask Crane again">Refresh</button></header>
<div id="notice" aria-live="polite"></div>
<div id="problem"></div>
<section class="card">
  <div class="tabs" role="tablist">
    <button data-tab="contracts" role="tab" aria-selected="true">Contracts<span class="count" id="count-contracts"></span></button>
    <button data-tab="author" role="tab">Author</button>
    <button data-tab="try" role="tab">Try</button>
    <button data-tab="publish" role="tab">Publish</button>
    <button data-tab="results" role="tab">Results<span class="count" id="count-results"></span></button>
  </div>
  <div class="body">
    <div data-panel="contracts"><div id="contracts"></div></div>
    <div data-panel="author" hidden>
      <form id="head-form" novalidate>
        <div class="grid2">
          <div class="field" data-field="name"><label for="h-name">Contract name</label><input type="text" id="h-name" placeholder="EscalationEligibility" spellcheck="false"></div>
          <div class="field" data-field="flow"><label for="h-flow">Flow</label><select id="h-flow"></select><div class="help">The Flow path the contract protects (from .crane/governance.yaml).</div></div>
          <div class="field" data-field="owner"><label for="h-owner">Owner</label><input type="text" id="h-owner" placeholder="support-platform" spellcheck="false"></div>
          <div class="field" data-field="scope"><label for="h-scope">Scope (globs)</label><input type="text" id="h-scope" placeholder="src/tickets/**" spellcheck="false"><div class="help">The analysis reads only these files; a call outside them is a gap, not a pass.</div></div>
          <div class="field" data-field="keys"><label for="h-keys">Subject keys</label><input type="text" id="h-keys" placeholder="ticket.id, requested_level" spellcheck="false"><div class="help">What makes two events about the same subject (correlation fields).</div></div>
          <div class="field" data-field="protect"><label for="h-protect">Protected operation</label><input type="text" id="h-protect" list="symbols" placeholder="unlockLevel(ticket.id, requested_level)" spellcheck="false"></div>
          <div class="field" data-field="invalidate"><label for="h-invalidate">State changes that invalidate a check</label><input type="text" id="h-invalidate" list="symbols" placeholder="updateTicket(ticket.id, _), resolveTicket(ticket.id)" spellcheck="false"></div>
          <div class="field" data-field="tests"><label for="h-tests">Test suite (node)</label><input type="text" id="h-tests" placeholder="test" spellcheck="false"><div class="help">A registered adapter runs it in an isolated copy; it also records the trace.</div></div>
          <div class="field" data-field="gate"><label for="h-gate">Enforcement stage</label><select id="h-gate"><option value="merge">Merge (full independent evaluation)</option><option value="post-edit">Post-edit (recomputed after each edit)</option><option value="pre-edit">Pre-edit (explains, never blocks)</option><option value="runtime">Runtime (detects only)</option></select></div>
        </div>
        <div class="row"><button class="btn" type="button" id="load-symbols">Find symbols in scope</button><span class="muted small" id="symbols-note">Functions found in scope fill the pickers.</span></div>
        <datalist id="symbols"></datalist>
      </form>
      <hr style="border:0;border-top:1px solid var(--line);margin:14px 0">
      <div class="row"><b class="grow">Rules</b><select id="r-template" aria-label="Template"></select><button class="btn" id="add-rule">Add rule</button></div>
      <div class="field" data-field="rules"><div id="rules" style="margin-top:8px"></div></div>
      <div class="muted small" id="unsupported"></div>
      <div class="row" style="margin-top:10px"><button class="btn primary" id="compose">Compose AgentScript</button><button class="btn" id="save">Save draft</button><span class="muted small">A draft is stored on this machine and has no authority.</span></div>
      <details style="margin-top:12px" id="advanced"><summary>Advanced: AgentScript</summary>
        <textarea class="code" id="source" spellcheck="false" aria-label="AgentScript"></textarea>
        <div class="row"><button class="btn" id="validate">Validate</button></div>
        <div id="diagnostics"></div>
      </details>
    </div>
    <div data-panel="try" hidden>
      <div class="row"><label for="t-name">Draft</label><select id="t-name" data-drafts style="width:auto"></select>
      <label class="check" style="margin:0"><input type="checkbox" id="t-tests"><span class="grow">Also run its tests<small>In an isolated copy; this records the trace evidence.</small></span></label>
      <button class="btn primary" id="try">Try against current code</button></div>
      <p class="muted small">The baseline of the current code under the draft: violations, gaps and what passes. Each rule's severity (advisory or blocking) is set in Author. Nothing here is enforced.</p>
      <div id="try-result"></div>
    </div>
    <div data-panel="publish" hidden>
      <div class="row"><label for="p-name">Draft</label><select id="p-name" data-drafts style="width:auto"></select><button class="btn" id="diff">Show what changes</button><button class="btn primary" id="approve" title="Types 'crane flow contract approve' into a terminal">Approve…</button></div>
      <div id="diff-result"></div>
    </div>
    <div data-panel="results" hidden><div id="results"></div></div>
  </div>
</section>
</div>`,
  script: `
let S = { contracts: [], templates: [], unsupported: [], flows: [], explain: null };
let rules = [];
let symbols = [];
const OUTCOME = { VIOLATION: ["violation", "bad"], UNRESOLVED: ["unresolved", "warn"], PENDING_EVIDENCE: ["pending evidence", "warn"], SATISFIED: ["satisfied", "ok"], NOT_APPLICABLE: ["not applicable", "muted"], EXCEPTION_APPLIED: ["exception applied (not a pass)", "warn"] };
const badge = (outcome) => { const pair = OUTCOME[outcome] || [String(outcome || "").toLowerCase(), "muted"]; return '<span class="outcome ' + pair[1] + '">' + esc(pair[0]) + "</span>"; };
const RANK = { VIOLATION: 0, UNRESOLVED: 1, PENDING_EVIDENCE: 2, EXCEPTION_APPLIED: 3, SATISFIED: 4, NOT_APPLICABLE: 5 };
const ordered = (results) => results.slice().sort((a, b) => (RANK[a.outcome] - RANK[b.outcome]) || String(a.rule).localeCompare(String(b.rule)) || String(a.method).localeCompare(String(b.method)));

function onState(state) {
  S = Object.assign({ contracts: [], templates: [], unsupported: [], flows: [], explain: null }, state);
  $("problem").innerHTML = S.problem ? '<div class="banner bad" role="alert"><span class="icon" aria-hidden="true">⚠</span><div class="grow"><b>' + esc(S.problem) + "</b></div></div>" : "";
  const active = S.contracts.filter((row) => row.state === "active").length;
  const drafts = S.contracts.filter((row) => row.state === "draft");
  $("summary").textContent = active + " active, " + drafts.length + " draft(s)" + (S.explain ? " · last result " + (S.explain.stale ? "stale" : "current") : "");
  $("count-contracts").textContent = S.contracts.length ? String(S.contracts.length) : "";
  $("count-results").textContent = S.explain ? String(S.explain.results.filter((row) => row.outcome !== "SATISFIED" && row.outcome !== "NOT_APPLICABLE").length) : "";
  $("h-flow").innerHTML = S.flows.length ? S.flows.map((flow) => '<option value="' + esc(flow) + '">' + esc(flow) + "</option>").join("") : '<option value="">No Flow in .crane/governance.yaml</option>';
  $("r-template").innerHTML = S.templates.map((item) => '<option value="' + esc(item.template) + '">' + esc(item.label) + "</option>").join("");
  $("unsupported").textContent = S.unsupported.length ? "Not supported in a rule: " + S.unsupported.join("; ") + "." : "";
  for (const select of document.querySelectorAll("[data-drafts]")) {
    const keep = select.value;
    select.innerHTML = drafts.length ? drafts.map((row) => '<option value="' + esc(row.name) + '">' + esc(row.name) + "</option>").join("") : '<option value="">No draft yet</option>';
    if (drafts.some((row) => row.name === keep)) select.value = keep;
  }
  renderContracts();
  renderResults();
  renderRules();
}

function lastResults(name) {
  return S.explain ? S.explain.results.filter((row) => row.contract === name) : [];
}

function renderContracts() {
  if (!S.contracts.length) { $("contracts").innerHTML = '<p class="empty-note">No flow contract yet. Write one under Author; it stays a draft until an admin approves it.</p>'; return; }
  $("contracts").innerHTML = '<table class="list"><thead><tr><th>Contract</th><th>Flow</th><th>State</th><th>Rules</th><th>Last result</th><th></th></tr></thead><tbody>' + S.contracts.map((row) => {
    const results = lastResults(row.name);
    const worst = ordered(results)[0];
    const last = row.state === "draft" ? '<span class="muted">drafts have no results</span>' : !results.length ? '<span class="muted">not verified on this machine</span>' : badge(worst.outcome) + (S.explain.stale ? ' <span class="outcome warn">stale</span>' : "");
    const state = row.state === "active" ? "v" + row.active + " active (" + esc(row.policy_version || "") + ")" : row.state === "draft" ? "draft, no authority" + (row.syntax_errors ? " · " + row.syntax_errors + " syntax error(s)" : "") : "retired";
    return "<tr><td><b>" + esc(row.name) + "</b></td><td>" + esc(row.flow) + "</td><td>" + state + "</td><td>" + esc(row.rules) + "</td><td>" + last + '</td><td><button class="btn" data-show="' + esc(row.name) + '" data-draft="' + (row.state === "draft") + '">Show</button>' + (row.state === "active" ? ' <button class="btn" data-tests="' + esc(row.name) + '">Run tests</button>' : "") + "</td></tr>";
  }).join("") + "</tbody></table>";
}

function pathList(steps) {
  if (!steps || !steps.length) return "";
  return '<ol class="path">' + steps.map((step) => "<li>" + (step.file && !String(step.file).startsWith("trace:") ? '<button class="linkish" data-open="' + esc(step.file) + '" data-line="' + esc(step.line) + '">' + esc(step.file + ":" + step.line) + "</button> " : '<span class="mono">' + esc(step.file) + "</span> ") + esc(step.symbol ? step.symbol + ": " : "") + esc(step.note) + "</li>").join("") + "</ol>";
}

function resultCard(row, stale, preview) {
  const kind = row.enforced ? "blocking" : row.severity === "advisory" ? "advisory" : "not enforced at " + esc(row.stage);
  const gap = row.gap ? '<div class="small"><b>Gap ' + esc(row.gap.code) + ":</b> " + esc(row.gap.message) + "<br><b>Evidence needed:</b> " + esc(row.gap.evidence) + "</div>" + pathList(row.gap.path) : "";
  const buttons = (row.actions || []).map((action) => {
    if (action.kind === "open" && action.file) return '<button class="btn" data-open="' + esc(action.file) + '" data-line="' + esc(action.line) + '">' + esc(action.label) + "</button>";
    if (action.kind === "run" && !preview) return '<button class="btn" data-tests="' + esc(row.contract) + '">' + esc(action.label) + "</button>";
    if (action.kind === "review" && !preview) return '<button class="btn" data-review="' + esc(row.rule) + '" data-revision="' + esc(String(row.revision || "").slice(0, 12)) + '">Request owner review</button>';
    return "";
  }).join(" ");
  return '<div class="rule-card"><div class="row"><b class="grow">' + esc(row.headline) + "</b>" + badge(row.outcome) + (stale ? '<span class="outcome warn">stale</span>' : "") + (preview ? '<span class="outcome warn">preview</span>' : "") + "</div>" +
    '<div class="muted small">' + esc(row.contract) + " v" + esc(row.contract_version) + " · " + esc(row.method) + " · " + kind + " · " + esc(row.stage) + " · " + esc(String(row.revision || "").slice(0, 12)) + "</div>" +
    (row.location ? '<div class="small mono">' + esc(row.location) + "</div>" : "") +
    '<div class="small">' + esc(row.message) + "</div>" + pathList(row.witness) + gap +
    (row.next ? '<div class="small"><b>Next:</b> ' + esc(row.next) + "</div>" : "") +
    (row.limitations && row.limitations.length ? '<details class="small"><summary>Limitations</summary><ul>' + row.limitations.map((line) => "<li>" + esc(line) + "</li>").join("") + "</ul></details>" : "") +
    (buttons ? '<div class="row" style="margin-top:6px">' + buttons + "</div>" : "") + "</div>";
}

function reportView(report, stale, preview) {
  const results = ordered(report.results || []);
  const open = results.filter((row) => row.outcome !== "SATISFIED" && row.outcome !== "NOT_APPLICABLE");
  const passed = results.filter((row) => row.outcome === "SATISFIED" || row.outcome === "NOT_APPLICABLE");
  const verdict = preview ? '<span class="preview-tag">Preview only, no authority.</span> ' : "";
  const head = '<div class="small">' + verdict + "Stage " + esc(report.stage) + " · revision " + esc(String(report.subject.revision || "").slice(0, 12)) + (report.subject.worktree_digest ? " (working tree)" : "") + " · " + (stale ? "stale: proves nothing about the current code" : report.passes ? "passes" : "does not pass") + "</div>";
  return head + (open.length ? open.map((row) => resultCard(row, stale, preview)).join("") : '<p class="muted">Nothing to act on.</p>') +
    (passed.length ? '<details><summary>' + passed.length + " satisfied or not applicable</summary>" + passed.map((row) => '<div class="small">' + badge(row.outcome) + " " + esc(row.headline) + " (" + esc(row.method) + ")</div>").join("") + "</details>" : "");
}

function renderResults() {
  const box = $("results");
  if (!S.explain) { box.innerHTML = '<p class="empty-note">' + esc(S.explainNote || "No verification result on this machine.") + " Run 'crane flow contract verify' (or Run tests above).</p>"; return; }
  const stale = S.explain.stale ? '<div class="stale small" role="status"><b>Stale result.</b> ' + esc(S.explain.stale_reasons.join("; ")) + ". Run 'crane flow contract verify' again; an old result is never a pass.</div>" : "";
  box.innerHTML = stale + reportView(S.explain, S.explain.stale, false);
}

// ---------------------------------------------------------------- the sentence builder
const FIELDS = {
  required_check: [["check", "Check (a call returning true or false)", "slaElapsed(ticket.id)", true], ["expect", "Must return", "", false]],
  forbidden_path: [["from", "Not reachable from (glob)", "src/legacy/**", false]],
  allowed_transition: [["per", "At most once per (keys)", "ticket.id, requested_level", false], ["duration", "Or: only this long after (240m, 4h)", "240m", false], ["event", "...the event", "createTicket", true]],
  preserve_value: [["field", "Value that keeps its creation value", "createdAt", false]],
  required_test: [["name", "Test name", "created_at_boundary", false]],
  owner_approval: [],
};
const EVIDENCE = { required_check: ["static", "trace"], forbidden_path: ["static"], allowed_transition: ["trace"], preserve_value: ["static", "trace"], required_test: ["test"], owner_approval: ["approval"] };

function readRules() {
  rules = rules.map((rule, index) => {
    const card = document.querySelector('[data-rule="' + index + '"]');
    if (!card) return rule;
    const next = Object.assign({}, rule);
    for (const input of card.querySelectorAll("[data-key]")) {
      const key = input.dataset.key;
      if (key === "evidence") continue;
      next[key] = key === "expect" ? input.value !== "false" : input.value;
    }
    next.evidence = [...card.querySelectorAll('[data-key="evidence"]:checked')].map((box) => box.value);
    return next;
  });
}

function renderRules() {
  const protect = $("h-protect").value;
  $("rules").innerHTML = rules.length ? rules.map((rule, index) => {
    const label = (S.templates.find((item) => item.template === rule.template) || {}).label || rule.template;
    const fields = (FIELDS[rule.template] || []).map(([key, title, hint, picker]) => key === "expect"
      ? '<div class="field" data-field="rule-' + index + '-expect"><label>' + title + '</label><select data-key="expect"><option value="true"' + (rule.expect !== false ? " selected" : "") + '>true</option><option value="false"' + (rule.expect === false ? " selected" : "") + ">false</option></select></div>"
      : '<div class="field" data-field="rule-' + index + "-" + key + '"><label>' + title + '</label><input type="text" data-key="' + key + '" value="' + esc(rule[key] || "") + '" placeholder="' + esc(hint) + '"' + (picker ? ' list="symbols"' : "") + ' spellcheck="false"></div>').join("");
    const evidence = (EVIDENCE[rule.template] || []).map((method) => '<label class="check" style="display:inline-flex;margin-right:10px"><input type="checkbox" data-key="evidence" value="' + method + '"' + (!rule.evidence || !rule.evidence.length || rule.evidence.includes(method) ? " checked" : "") + "> " + method + "</label>").join("");
    return '<div class="rule-card" data-rule="' + index + '"><div class="row"><b class="grow">' + esc(label) + '</b><button class="btn" data-remove-rule="' + index + '" aria-label="Remove rule ' + esc(rule.id) + '">Remove</button></div><div class="grid2">' +
      '<div class="field" data-field="rule-' + index + '-id"><label>Rule id</label><input type="text" data-key="id" value="' + esc(rule.id) + '" spellcheck="false"></div>' +
      '<div class="field"><label>Title</label><input type="text" data-key="title" value="' + esc(rule.title || "") + '" placeholder="eligibility"></div>' + fields +
      '<div class="field"><label>Severity</label><select data-key="severity"><option value="blocking"' + (rule.severity !== "advisory" ? " selected" : "") + '>Blocking (fails the gate)</option><option value="advisory"' + (rule.severity === "advisory" ? " selected" : "") + ">Advisory (reported only)</option></select></div>" +
      '<div class="field"><label>Remediation (shown as the next step)</label><input type="text" data-key="remediation" value="' + esc(rule.remediation || "") + '"></div>' +
      '</div><div class="small">Evidence: ' + evidence + '</div><div class="sentence" data-sentence="' + index + '"></div></div>';
  }).join("") : '<p class="empty-note">Pick a template and add a rule.</p>';
  for (let index = 0; index < rules.length; index++) preview(index, protect);
}

async function preview(index, protect) {
  const result = await ask("load:preview", { rule: rules[index], protect });
  const line = document.querySelector('[data-sentence="' + index + '"]');
  if (line) line.textContent = result.data || "";
}

function head() {
  return { name: $("h-name").value, flow: $("h-flow").value, owner: $("h-owner").value, scope: $("h-scope").value, keys: $("h-keys").value, protect: $("h-protect").value, invalidate: $("h-invalidate").value, tests: $("h-tests").value, gate: $("h-gate").value };
}

function diagnosticsView(list) {
  if (!list || !list.length) return '<p class="small" style="color:var(--ok)">✓ No findings.</p>';
  return '<ul class="small">' + list.map((item) => "<li><b>" + esc(item.severity) + " " + esc(item.code) + "</b> line " + esc(item.line) + ": " + esc(item.message) + (item.hint ? ' <span class="muted">(' + esc(item.hint) + ")</span>" : "") + "</li>").join("") + "</ul>";
}

$("rules").addEventListener("input", (event) => { readRules(); const card = event.target.closest("[data-rule]"); if (card) preview(Number(card.dataset.rule), $("h-protect").value); });
$("rules").addEventListener("change", () => { readRules(); for (let index = 0; index < rules.length; index++) preview(index, $("h-protect").value); });
$("h-protect").addEventListener("change", () => { for (let index = 0; index < rules.length; index++) preview(index, $("h-protect").value); });
$("add-rule").addEventListener("click", () => {
  readRules();
  const template = $("r-template").value;
  if (!template) return;
  const prefix = ($("h-name").value.replace(/[^A-Z]/g, "").slice(0, 3) || "R");
  rules.push({ template, id: prefix + "-" + String(rules.length + 1).padStart(2, "0"), severity: "blocking", evidence: [] });
  renderRules();
});
$("rules").addEventListener("click", (event) => { const button = event.target.closest("[data-remove-rule]"); if (!button) return; readRules(); rules.splice(Number(button.dataset.removeRule), 1); renderRules(); });
$("load-symbols").addEventListener("click", async (event) => {
  const result = await perform(event.currentTarget, "load:symbols", { scope: $("h-scope").value });
  if (!result.ok) return;
  symbols = (result.data && result.data.symbols) || [];
  $("symbols").innerHTML = symbols.map((row) => '<option value="' + esc(row.name + "(" + (row.params || []).join(", ") + ")") + '">' + esc(row.file + ":" + row.line) + "</option>").join("");
  $("symbols-note").textContent = symbols.length + " function(s) in scope. " + ((result.data && result.data.observable) || "");
});
$("compose").addEventListener("click", async (event) => {
  readRules();
  clearErrors(document.body);
  const result = await perform(event.currentTarget, "compose", { head: head(), rules });
  if (!result.ok || !result.data) return;
  $("source").value = result.data.source || "";
  $("diagnostics").innerHTML = diagnosticsView(result.data.diagnostics);
  $("advanced").open = true;
});
$("validate").addEventListener("click", async (event) => {
  const result = await perform(event.currentTarget, "load:validate", { source: $("source").value });
  if (result.data) $("diagnostics").innerHTML = diagnosticsView(result.data.diagnostics);
});
$("save").addEventListener("click", async (event) => {
  const result = await perform(event.currentTarget, "save", { source: $("source").value });
  if (result.data) $("diagnostics").innerHTML = diagnosticsView(result.data.diagnostics);
});
$("try").addEventListener("click", async (event) => {
  const result = await perform(event.currentTarget, "try", { name: $("t-name").value, tests: $("t-tests").checked });
  $("try-result").innerHTML = result.ok && result.data ? reportView(result.data, false, true) : "";
});
$("diff").addEventListener("click", async (event) => {
  const result = await perform(event.currentTarget, "load:diff", { name: $("p-name").value });
  if (!result.ok || !result.data) { $("diff-result").innerHTML = ""; return; }
  const data = result.data;
  const changes = (data.changes || []).map((change) => "<li><b>" + esc(change.change) + " " + esc(change.rule) + "</b>: " + esc(change.detail) + (change.weakens ? ' <span class="outcome bad">weakens the policy</span>' : "") + "</li>").join("");
  const paths = (data.affected_paths || []).map((path) => '<li class="mono small">' + esc(path) + "</li>").join("");
  $("diff-result").innerHTML = '<dl class="small"><dt><b>Version</b></dt><dd>' + (data.active ? "v" + esc(data.active.version) + " (" + esc(data.active.policy_version) + ")" : "no active version") + " → draft " + esc(data.policy_version) + "</dd>" +
    "<dt><b>Approver</b></dt><dd>" + esc(data.approver.required) + " (" + (data.approver.this_machine_is_admin ? "this machine holds one" : "this machine does not hold one") + ")</dd>" +
    "<dt><b>Signature of the active policy</b></dt><dd>" + esc(data.signature) + "</dd>" +
    "<dt><b>Valid</b></dt><dd>" + (data.valid ? "yes" : "no: fix the findings before approving") + "</dd></dl>" +
    "<b>Rule changes</b>" + (changes ? "<ul class=small>" + changes + "</ul>" : '<p class="muted small">None.</p>') +
    "<b>Affected paths</b>" + (paths ? "<ul>" + paths + "</ul>" : '<p class="muted small">No modeled path reaches the protected operation.</p>') + diagnosticsView(data.diagnostics);
});
$("approve").addEventListener("click", (event) => perform(event.currentTarget, "approve", { name: $("p-name").value }));
$("refresh").addEventListener("click", () => vscode.postMessage({ type: "refresh" }));
$("recompute").addEventListener("click", (event) => perform(event.currentTarget, "diagnostics", {}));
document.addEventListener("click", (event) => {
  const open = event.target.closest("[data-open]");
  if (open) { perform(null, "open", { file: open.dataset.open, line: Number(open.dataset.line) }); return; }
  const tests = event.target.closest("[data-tests]");
  if (tests) { perform(tests, "tests", { name: tests.dataset.tests }); return; }
  const review = event.target.closest("[data-review]");
  if (review) { perform(review, "review", { rule: review.dataset.review, revision: review.dataset.revision }); return; }
  const show = event.target.closest("[data-show]");
  if (show) perform(show, "show", { name: show.dataset.show, draft: show.dataset.draft === "true" });
});
vscode.postMessage({ type: "ready" });
`,
};
