// Landscape for VS Code: set up Crane in a repository, create policies, checkpoints, and selection
// contracts from the editor, see where selections are and whether they pass, manage zones, flows,
// and context packs in .crane/governance.yaml, and see them as Crane's governance graph with the
// agents working in them.
// Everything runs through the Crane CLI; decorations never modify source files, and governance
// edits are validated and signed by Crane (only admins can sign) and reversible.

import { execFile } from "child_process";
import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as vscode from "vscode";

import { CommandResult, CraneStatus, craneStatus, Finding, parseJson, RELEASES_URL, runCrane, selectionArgs, streamCrane, selectionIdFrom, Span, TestReport, ValidateReport } from "./core/crane";
import { activate as activateEntity, addContext, addFlow, addZone, attachToFlow, attachToZone, entities, linkZones, removeFlow, removeZone, sourcePaths, unlinkZones, ZoneInput } from "./core/governance";
import { busiest, GraphData } from "./core/graph";
import { parsePolicies, Policy } from "./core/policies";
import { checkName, confirmation, ownerKey, repoArgs } from "./core/setup";
import { FoxxPanel, PanelHost, PanelState, Progress, ResultAction, RunResult, SelectionInfo } from "./panel";
import { contextLabel, guidanceLines, LiveContext, liveFresh } from "./core/live";
import { FoxxGraph, GraphHost, Positions } from "./graphView";
import { FoxxSidebar, SidebarHost, SidebarState } from "./sidebar";
import { Bricks } from "./bricksView";
import { AGENTS_PAGE, AGENTS_PANEL, agentsHost, AgentsTree } from "./agentsPanel";
import { BRICKS_PAGE, BRICKS_PANEL, bricksHost, BricksLauncher } from "./bricksPanel";
import { NETWORK_PAGE, networkHost } from "./networkPanel";
import { CONTRACTS_PAGE, CONTRACTS_PANEL, contractsHost } from "./contractsPanel";
import { ContractEditor } from "./contracts";
import { PROTECTION_PAGE, PROTECTION_PANEL, protectionHost } from "./protectionPanel";
import { newNotices, Notice, ProtectionStatus, statusItem } from "./core/protection";
import { Dialogs, PanelDeps, scratch, showMarkdown, Workbench } from "./workbench";
import { IMPACT_PAGE, IMPACT_PANEL, ImpactRequest, ImpactSession, impactHost } from "./impactPanel";
import { Anchors } from "./anchors";
import { Network } from "./network";

/** A registry record as stored in .crane/registry.json (only the fields Landscape shows). */
interface RegistryRecord {
  id: string;
  name: string | null;
  operation: "preserve" | "target";
  change_type: string | null;
  policy: string;
}

let output: vscode.OutputChannel;
let diagnostics: vscode.DiagnosticCollection;
let lastGovernanceText: string | undefined;
const outcomes = new Map<string, CommandResult["outcome"]>();
let spans: Record<string, Span | null> = {};
let records: RegistryRecord[] = [];
let status: vscode.StatusBarItem;
let extensionUri: vscode.Uri;
let lastSelection: SelectionInfo | undefined;
let extensionVersion = "";
/** The extension's context, for remembering graph positions per workspace. */
let extensionContext: vscode.ExtensionContext | undefined;
/** The latest agent context Crane published, while it is fresh. */
let liveContext: LiveContext | undefined;
/** The Bricks view, once activated. */
let bricks: Bricks | undefined;
/** What was done in this window, newest first (the sidebar's Activity). */
const activity: SidebarState["activity"] = [];

/**
 * Remember an action and its outcome for the sidebar's Activity list.
 * @param label what was done
 * @param ok whether it worked
 * @param message what the person was told
 */
function remember(label: string, ok: boolean, message: string): void {
  activity.unshift({ at: Date.now(), label, ok, message: message.length > 160 ? `${message.slice(0, 160)}…` : message });
  activity.length = Math.min(activity.length, 15);
  FoxxSidebar.update();
}

/**
 * Where a selection stands: its last test outcome, UNRESOLVED when Crane cannot find it, else
 * PENDING (not tested in this window).
 * @param id selection id
 * @returns outcome
 */
function outcomeOf(id: string): string {
  return outcomes.get(id) ?? (spans[id] === null ? "UNRESOLVED" : "PENDING");
}

/** The configured Crane executable. */
function executable(): string {
  return vscode.workspace.getConfiguration("foxx").get<string>("cranePath", "crane");
}

/** The check of the configured Crane, run once (and again when "foxx.cranePath" changes). */
let craneChecked: Promise<CraneStatus> | undefined;
/** Its result, once known. */
let craneKnown: CraneStatus | undefined;
/** Whether the person was already told that Crane cannot be used. */
let craneWarned = false;

/**
 * Check that the configured Crane exists and is new enough for every command Landscape runs. An old
 * Crane (before 'crane governance sign') would make every zone, flow, and context change fail and
 * be reverted, so nothing runs until this passes.
 * @returns status
 */
function checkCrane(): Promise<CraneStatus> {
  if (!craneChecked) {
    const configured = executable();
    craneChecked = runCrane(configured, root() ?? gitFolder() ?? os.homedir(), ["--version"]).then(async (result) => {
      let status = craneStatus(configured, result);
      if (status.state === "outdated") status = craneStatus(configured, result, await locate(configured));
      craneKnown = status;
      return status;
    });
  }
  return craneChecked;
}

/**
 * Find where a bare executable name resolves, so the person knows which Crane is too old.
 * @param name executable name or path
 * @returns full path, or undefined
 */
function locate(name: string): Promise<string | undefined> {
  if (path.isAbsolute(name)) return Promise.resolve(name);
  return new Promise((resolve) => {
    execFile(process.platform === "win32" ? "where" : "which", [name], { windowsHide: true }, (error, stdout) => resolve(error ? undefined : String(stdout).split(/\r?\n/)[0].trim() || undefined));
  });
}

/**
 * Tell the person once that Crane cannot be used, with ways to fix it.
 * @param status the failed check
 */
async function warnCrane(status: CraneStatus): Promise<void> {
  if (craneWarned || status.state === "ok") return;
  craneWarned = true;
  updateStatus(lastReport);
  const choice = await vscode.window.showErrorMessage(`Landscape: ${status.message}`, "Download Crane", "Set Crane Path");
  if (choice) craneFix(choice === "Download Crane" ? "crane:download" : "crane:path");
}

/**
 * Open the way to fix an unusable Crane.
 * @param id crane:download (the release page) or crane:path (the setting)
 */
function craneFix(id: string): void {
  if (id === "crane:download") void vscode.env.openExternal(vscode.Uri.parse(RELEASES_URL));
  else void vscode.commands.executeCommand("workbench.action.openSettings", "foxx.cranePath");
}

/** Where the panel was opened from (DASHBOARD.md F31.2). */
type OpenedFrom = "TITLE_BUTTON" | "KEYBINDING" | "EXPLORER" | "STATUS_BAR" | "SIDEBAR" | "CODE_LENS";

/**
 * Record an event of the editor side (DASHBOARD.md F31) with 'crane foxx event'. It runs in the
 * background, writes nothing to the Landscape output, and never changes or delays what the person did.
 * @param name event name (FOXX_...)
 * @param fields attributes as key=value; empty values are left out
 */
function record(name: string, fields: Record<string, string | number | boolean | undefined>): void {
  const directory = root();
  // Older Crane releases do not record editor events; nothing is started for them
  if (!directory || !craneKnown?.events) return;
  const pairs = Object.entries({ ...fields, extension_version: extensionVersion })
    .filter(([, value]) => value !== undefined && value !== "")
    .map(([key, value]) => `${key}=${String(value).replace(/\s+/g, " ").slice(0, 200)}`);
  void runCrane(executable(), directory, ["foxx", "event", name, ...pairs]);
}

/**
 * Name why a Crane command or governance change failed, for the event (DASHBOARD.md F31.3).
 * @param message what the person was told
 * @returns failure_state
 */
function failureOf(message: string): string {
  const text = message.toLowerCase();
  if (text.includes("admin")) return "NOT_ADMIN";
  if (text.includes("sign")) return "SIGN_FAILED";
  if (text.includes("not kept")) return "VALIDATION_FAILED";
  if (text.startsWith("select") || text.startsWith("choose") || text.startsWith("give") || text.includes("name:")) return "INVALID_INPUT";
  return "CRANE_ERROR";
}

/**
 * Describe an editor's selection for the panel: file, lines, the enclosing function (from the
 * language's document symbols), and a short preview.
 * @param editor text editor
 * @returns the selection, or undefined for a non-file editor
 */
async function describeSelection(editor: vscode.TextEditor | undefined): Promise<SelectionInfo | undefined> {
  if (!editor || editor.document.uri.scheme !== "file") return undefined;
  const { selection, document } = editor;
  const start = selection.start.line + 1;
  const end = selection.end.character === 0 && selection.end.line > selection.start.line ? selection.end.line : selection.end.line + 1;
  let symbol: string | undefined;
  try {
    const symbols = (await vscode.commands.executeCommand<vscode.DocumentSymbol[]>("vscode.executeDocumentSymbolProvider", document.uri)) ?? [];
    const functions = [vscode.SymbolKind.Function, vscode.SymbolKind.Method, vscode.SymbolKind.Constructor];
    // The innermost function or method containing the start of the selection
    const visit = (list: vscode.DocumentSymbol[]): void => {
      for (const item of list) {
        if (!item.range.contains(selection.start)) continue;
        if (functions.includes(item.kind)) symbol = item.name.replace(/\(.*$/, "");
        visit(item.children ?? []);
      }
    };
    visit(symbols);
  } catch {
    symbol = undefined;
  }
  const text = document.getText(selection.isEmpty ? document.lineAt(selection.start.line).range : selection);
  return { uri: document.uri.toString(), file: relative(document.uri.fsPath), start, end, empty: selection.isEmpty, symbol, preview: text.length > 400 ? `${text.slice(0, 400)}…` : text };
}

/**
 * Describe a whole file for the panel, as if every line of it were selected.
 * @param uri file
 * @returns the file as a selection, or undefined when it cannot be opened as text
 */
async function describeFile(uri: vscode.Uri): Promise<SelectionInfo | undefined> {
  try {
    const document = await vscode.workspace.openTextDocument(uri);
    const text = document.getText();
    return { uri: uri.toString(), file: relative(uri.fsPath), start: 1, end: Math.max(1, document.lineCount), empty: false, preview: text.length > 400 ? `${text.slice(0, 400)}…` : text };
  } catch {
    return undefined;
  }
}

/**
 * Open the Landscape panel (the editor title button, Ctrl+Alt+F, and the menus). It works on a block of
 * code: the active editor's selection, or a whole file chosen in the Explorer; with neither, it
 * asks for a selection instead.
 * @param file file chosen in the Explorer, if any
 */
async function openPanel(file: vscode.Uri | undefined, from: OpenedFrom): Promise<void> {
  /** Record that the panel refused to open, and why. */
  const refused = (failure: string, statement: string) =>
    record("FOXX_PANEL_REFUSED", { status: "REFUSED", failure_state: failure, statement, opened_from: from });
  if (file?.scheme === "file") {
    const whole = await describeFile(file);
    if (!whole) {
      refused("FILE_UNREADABLE", "File cannot be opened as text.");
      void vscode.window.showErrorMessage("Landscape: this file cannot be opened as text.");
      return;
    }
    lastSelection = whole;
  } else {
    const editor = vscode.window.activeTextEditor;
    if (!editor || editor.document.uri.scheme !== "file" || editor.selection.isEmpty) {
      refused(editor && editor.document.uri.scheme !== "file" ? "NOT_A_FILE" : "NO_SELECTION", "No code block was selected.");
      void vscode.window.showErrorMessage("Please select a code block first.");
      return;
    }
    lastSelection = await describeSelection(editor);
  }
  record("FOXX_PANEL_OPENED", {
    status: "OPENED",
    statement: "Landscape panel opened for the selected code.",
    opened_from: from,
    selected_lines: lastSelection ? lastSelection.end - lastSelection.start + 1 : undefined,
    enclosing_function: lastSelection?.symbol,
  });
  FoxxPanel.show(extensionUri, panelHost, lastSelection);
}

/** A step of a running action, reported to the panel as it starts and ends. */
type Step = <T>(id: string, label: string, work: () => Promise<T>, judge?: (value: T) => { ok: boolean; detail?: string }) => Promise<T>;

/**
 * Make a step runner that reports each step to the panel.
 * @param progress the panel's progress callback
 * @returns step runner
 */
function stepper(progress: Progress): Step {
  return async (id, label, work, judge) => {
    const started = Date.now();
    progress({ id, label, state: "running" });
    try {
      const value = await work();
      const verdict = judge ? judge(value) : { ok: true };
      progress({ id, label, state: verdict.ok ? "done" : "failed", detail: verdict.detail, ms: Date.now() - started });
      return value;
    } catch (error) {
      progress({ id, label, state: "failed", detail: (error as Error).message, ms: Date.now() - started });
      throw error;
    }
  };
}

/** A step runner that reports nothing (commands run outside the panel). */
const quietStep: Step = (_id, _label, work) => work();

/** Buttons that fix an unusable Crane. */
const CRANE_FIXES: ResultAction[] = [
  { id: "crane:download", label: "Download Crane", kind: "command" },
  { id: "crane:path", label: "Set Crane path", kind: "command" },
  { id: "crane:recheck", label: "Check again", kind: "command" },
];

/** The latest validation, for the panel's header. */
let lastReport: ValidateReport | undefined;

/** The latest governance graph from Crane, and why there is none when it failed. */
let lastGraph: GraphData | undefined;
let graphError: string | undefined;
/** The graph request in flight, so views asking together share one Crane run. */
let graphRunning: Promise<GraphData | undefined> | undefined;

/**
 * Ask Crane for the governance graph ('crane governance graph --json') and update the views. It
 * runs quietly: nothing is written to the Landscape output unless it fails.
 * @returns the graph, or undefined (graphError says why)
 */
function refreshGraph(): Promise<GraphData | undefined> {
  graphRunning ??= (async () => {
    const directory = root();
    const checked = await checkCrane();
    if (!directory || checked.state !== "ok") {
      graphError = !directory ? "Crane is not set up in this repository." : checked.message;
      return undefined;
    }
    const result = await runCrane(executable(), directory, ["governance", "graph", "--json"]);
    const data = result.code === 0 ? parseJson<GraphData>(result) : undefined;
    if (data) {
      lastGraph = data;
      graphError = undefined;
    } else {
      const message = (result.stderr || result.stdout).trim().replace(/^crane: /, "");
      graphError = /usage: crane governance sign/.test(message)
        ? `Crane ${checked.version ?? ""} cannot report the governance graph yet; install the latest Crane.`
        : `crane governance graph failed: ${message || "no JSON output"}`;
      output.appendLine(`$ crane governance graph --json\n${message}`);
    }
    return data;
  })().finally(() => {
    graphRunning = undefined;
    if (graphError) lastGraph = undefined;
    decorateAll();
    FoxxSidebar.update();
    FoxxGraph.update(lastGraph, graphError);
    Workbench.update(BRICKS_PANEL);
    Workbench.update(AGENTS_PANEL);
  });
  return graphRunning;
}

/** The extension side of the graph panel. */
const graphHost: GraphHost = {
  load: async (refresh) => {
    if (refresh || !lastGraph) await refreshGraph();
    return { data: lastGraph, error: graphError };
  },
  open: async (id) => {
    const target = lastGraph?.nodes.find((node) => node.id === id)?.open;
    const directory = root();
    if (!target || !directory) return;
    const absolute = path.resolve(directory, target.path);
    const inside = path.relative(directory, absolute);
    if (inside.startsWith("..") || path.isAbsolute(inside) || !fs.existsSync(absolute)) {
      void vscode.window.showWarningMessage(`Landscape: ${target.path} is not a file of this repository.`);
      return;
    }
    const line = Math.max(0, target.line - 1);
    const editor = await vscode.window.showTextDocument(vscode.Uri.file(absolute), { preview: false, viewColumn: vscode.ViewColumn.One, selection: new vscode.Range(line, 0, line, 0) });
    editor.revealRange(new vscode.Range(line, 0, line, 0), vscode.TextEditorRevealType.InCenterIfOutsideViewport);
  },
  positions: () => extensionContext?.workspaceState.get<Positions>("foxx.graph.positions") ?? {},
  savePositions: (positions) => void extensionContext?.workspaceState.update("foxx.graph.positions", positions),
  link: (from, to) => editGraph("link zones", (text) => linkZones(text, from, to)),
  unlink: (from, to) => editGraph("unlink zones", (text) => unlinkZones(text, from, to)),
  remove: async (kind, id, reason) => {
    if (kind === "selection") return removeSelection(id, reason ?? "");
    const result = await editGraph(`remove ${kind}`, (text) => (kind === "zone" ? removeZone(text, id) : removeFlow(text, id)));
    if (!result.ok) return result;
    // The subagents acting on what was removed end with it
    const pruned = await craneJson<{ terminated?: unknown[] }>(["flow", "subagent", "prune"]);
    const ended = pruned.data?.terminated?.length ?? 0;
    return { ...result, message: `${result.message}${ended ? ` ${ended} subagent${ended === 1 ? "" : "s"} terminated.` : ""}${pruned.error ? ` (Subagents were not checked: ${pruned.error})` : ""}` };
  },
  command: (id) => panelHost.command(id),
  scenarios: async (flow, action) => {
    const answer = await craneJson<{ scenarios?: unknown[] }>(["flow", "scenarios", action, flow]);
    return { scenarios: answer.data?.scenarios, error: answer.error };
  },
  saveScenarios: async (flow, scenarios) => {
    const answer = await craneJson<{ scenarios?: unknown[] }>(["flow", "scenarios", "save", flow, "--file", "-"], JSON.stringify({ scenarios }));
    record("FOXX_ACTION_RUN", { status: answer.error ? "FAILED" : "OK", failure_state: answer.error ? failureOf(answer.error) : "NA", statement: answer.error ? "Test scenarios refused." : "Test scenarios saved.", panel_action: "SAVE_SCENARIOS" });
    return answer.error ? { ok: false, message: answer.error } : { ok: true, message: answer.message ?? `Saved the scenarios of ${flow} to .crane/scenarios/${flow}.json; commit it with .crane.` };
  },
  implementTests: (flow, scenarios) => implementTests(flow, scenarios),
  openLink: async (url) => {
    if (/^https:\/\//.test(url)) await vscode.env.openExternal(vscode.Uri.parse(url));
  },
  saveText: async (name, text) => {
    const directory = root();
    const target = await vscode.window.showSaveDialog({ defaultUri: vscode.Uri.file(path.join(directory ?? os.homedir(), name)), filters: { Text: ["txt"] }, saveLabel: "Download" });
    if (!target) return { ok: false, message: "Download cancelled." };
    await vscode.workspace.fs.writeFile(target, Buffer.from(text, "utf8"));
    return { ok: true, message: `Saved ${path.basename(target.fsPath)}.` };
  },
  // The subagents working on the flow (Crane counts flow and zone targets), the catalog, and the
  // organization's models (each with at most one tag)
  subagents: async (flow) => {
    const [listed, catalog, models] = await Promise.all([
      craneJson<{ watchers?: unknown[] }>(["flow", "subagent", "list", "--all", "--flow", flow]),
      craneJson<unknown>(["flow", "subagent", "catalog"]),
      craneJson<{ models?: unknown[] }>(["flow", "models"]),
    ]);
    return { subagents: listed.data?.watchers, catalog: catalog.data, models: models.data?.models, error: listed.error ?? catalog.error ?? models.error };
  },
  // A change of a subagent's models, pin, or quiet days; it waits for approval like any configuration
  configure: async (id, patch) => {
    const answer = await craneJson<unknown>(["flow", "subagent", "configure", id, "--config", JSON.stringify(patch)]);
    record("FOXX_ACTION_RUN", { status: answer.error ? "FAILED" : "OK", failure_state: answer.error ? failureOf(answer.error) : "NA", statement: answer.error ? "Subagent change refused." : "Subagent change waits for approval.", panel_action: "SUBAGENT_CONFIGURE" });
    return answer.error ? { ok: false, message: answer.error } : { ok: true, message: answer.message ?? `${id}: the change waits for approval.` };
  },
  // A subagent works on another flow or zone, or leaves one; it waits for approval
  travel: async (id, to, from) => {
    const answer = await craneJson<unknown>(["flow", "subagent", "travel", id, ...(to ? ["--to", to] : []), ...(from ? ["--from", from] : [])]);
    record("FOXX_ACTION_RUN", { status: answer.error ? "FAILED" : "OK", failure_state: answer.error ? failureOf(answer.error) : "NA", statement: answer.error ? "Subagent travel refused." : "Subagent travel waits for approval.", panel_action: "SUBAGENT_TRAVEL" });
    return answer.error ? { ok: false, message: answer.error } : { ok: true, message: answer.message ?? `${id}: the travel waits for approval.` };
  },
  // The organization's models: one tag each (or none), available or not, added or removed (signed by Crane)
  model: async (action, model, value, provider) => {
    const args = action === "tag" ? ["flow", "models", "tag", model, value || "none"]
      : action === "available" ? ["flow", "models", "available", model, value === "off" ? "off" : "on"]
      : action === "remove" ? ["flow", "models", "remove", model]
      : ["flow", "models", "add", "--provider", provider ?? "", "--model", model, ...(value ? ["--tag", value] : [])];
    const answer = await craneJson<unknown>(args);
    record("FOXX_ACTION_RUN", { status: answer.error ? "FAILED" : "OK", failure_state: answer.error ? failureOf(answer.error) : "NA", statement: answer.error ? "Model change refused." : "Model change signed.", panel_action: `MODEL_${action.toUpperCase()}` });
    return answer.error ? { ok: false, message: answer.error } : { ok: true, message: answer.message ?? `${model}: done.` };
  },
  decide: async (id, decision) => {
    const answer = await craneJson<unknown>(["flow", "subagent", decision, id]);
    record("FOXX_ACTION_RUN", { status: answer.error ? "FAILED" : "OK", failure_state: answer.error ? failureOf(answer.error) : "NA", statement: answer.error ? "Subagent decision refused." : "Subagent decision kept.", panel_action: `SUBAGENT_${decision.toUpperCase()}` });
    return answer.error ? { ok: false, message: answer.error } : { ok: true, message: answer.message ?? `${id}: ${decision} done.` };
  },
};

/** What 'crane flow scenarios implement' reports (flow/implement.rs). */
interface ImplementReport {
  branch: string;
  base: string;
  commit: string;
  files: string[];
  written: string[];
  skipped: { id: string; title: string; reason: string }[];
  status: "OPENED" | "EXISTS" | "PUSHED" | "COMMITTED";
  pull_request?: string | null;
  detail: string;
}

/**
 * Save a flow's reviewed scenarios, then have the agent chosen in the settings write the accepted
 * ones as tests ('crane flow scenarios implement'): Crane runs it in a separate worktree on a new
 * branch, checks that only test files changed, commits, pushes, and opens the pull request. The
 * model the flow's active subagent uses now is handed to the agent. Each step shows in a
 * notification while it runs (the agent can take minutes).
 * @param flow flow
 * @param scenarios the reviewed scenarios, as the Tests tab holds them
 * @returns whether tests were written, what to tell the person, and the link of the pull request
 */
async function implementTests(flow: string, scenarios: unknown[]): Promise<RunResult & { link?: string }> {
  const saved = await graphHost.saveScenarios(flow, scenarios);
  if (!saved.ok) return saved;
  const checked = await checkCrane();
  if (checked.state !== "ok") return { ok: false, message: checked.message ?? "Crane cannot be used.", actions: CRANE_FIXES };
  const directory = root();
  if (!directory) return { ok: false, message: "Open a repository folder first." };
  const settings = vscode.workspace.getConfiguration("foxx");
  const agent = settings.get<string>("testAgent", "claude");
  const command = settings.get<string>("testAgentCommand", "").trim();
  // The model the flow's first active subagent uses now (its ladder) is handed to the agent
  const working = await craneJson<{ watchers?: { status?: string; model?: { model?: string } }[] }>(["flow", "subagent", "list", "--flow", flow]);
  const model = working.data?.watchers?.find((watcher) => watcher.status === "ACTIVE" && watcher.model?.model)?.model?.model;
  const args = ["flow", "scenarios", "implement", flow, "--agent", agent, ...(model ? ["--model", model] : []), ...(command ? ["--command", command] : []), "--json"];
  output.appendLine(`$ crane ${args.join(" ")}`);
  const result = await vscode.window.withProgress(
    { location: vscode.ProgressLocation.Notification, title: `Landscape: tests for ${flow}`, cancellable: false },
    (progress) => streamCrane(executable(), directory, args, (line) => {
      output.appendLine(line);
      progress.report({ message: line });
    }),
  );
  const envelope = parseJson<{ data?: ImplementReport; summary?: string }>(result);
  const report = result.code === 0 ? envelope?.data : undefined;
  if (!report) {
    const message = (result.stderr.split(/\r?\n/).filter((line) => line.trim()).pop() ?? result.stdout).replace(/^crane: /, "").trim();
    record("FOXX_ACTION_RUN", { status: "FAILED", failure_state: failureOf(message), statement: "Tests were not written.", panel_action: "IMPLEMENT_SCENARIOS" });
    return { ok: false, message: message || "crane flow scenarios implement failed; see the Landscape output.", actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] };
  }
  record("FOXX_ACTION_RUN", { status: "OK", failure_state: "NA", statement: `Tests written: ${report.status}.`, panel_action: "IMPLEMENT_SCENARIOS" });
  const link = report.pull_request ?? undefined;
  const left = report.skipped.length ? ` Left out: ${report.skipped.map((skip) => `${skip.title || skip.id} (${skip.reason})`).join("; ")}.` : "";
  const message = `${report.files.length} test file(s) for ${report.written.length} scenario(s) on ${report.branch}. ${link ? `Pull request: ${link}` : report.detail}.${left}`;
  if (link) {
    void vscode.window.showInformationMessage(`Landscape: the tests for ${flow} are in a pull request.`, "Open pull request").then((choice) => {
      if (choice) void vscode.env.openExternal(vscode.Uri.parse(link));
    });
  }
  return { ok: true, message, link };
}

/**
 * Run a Crane command with JSON output in the repository and read its envelope.
 * @param args arguments (--json is added)
 * @param input standard input
 * @returns the envelope's data and message, or why it failed
 */
async function craneJson<T>(args: string[], input = ""): Promise<{ data?: T; message?: string; error?: string }> {
  const checked = await checkCrane();
  if (checked.state !== "ok") return { error: checked.message ?? "Crane cannot be used." };
  const directory = root();
  if (!directory) return { error: "Open a repository folder first." };
  const result = await runCrane(executable(), directory, [...args, "--json"], input);
  const envelope = parseJson<{ data?: T; message?: string; summary?: string }>(result);
  if (result.code !== 0 || !envelope) {
    const message = (result.stderr || result.stdout).trim().replace(/^crane: /, "");
    output.appendLine(`$ crane ${args.join(" ")} --json\n${message}`);
    return { error: message || `crane ${args.slice(0, 3).join(" ")} failed` };
  }
  return { data: envelope.data, message: envelope.message ?? envelope.summary };
}

/**
 * Remove a preserve or target selection. Crane does the work and refuses it inside an agent session,
 * so it only happens from a person's click here.
 * @param id selection id
 * @param reason why, for the audit trail
 * @returns whether it was removed, and what to tell the person
 */
async function removeSelection(id: string, reason: string): Promise<RunResult> {
  if (!reason.trim()) return { ok: false, message: "Say why the selection is removed; it is recorded." };
  const checked = await checkCrane();
  if (checked.state !== "ok") return { ok: false, message: checked.message ?? "Crane cannot be used.", actions: CRANE_FIXES };
  const directory = root();
  if (!directory) return { ok: false, message: "Open a repository folder first." };
  const result = await runCrane(executable(), directory, ["selection", "remove", id, "--reason", reason, "--format", "json"]);
  const envelope = parseJson<{ status?: string; summary?: string }>(result);
  const ok = result.code === 0 && envelope?.status === "ok";
  const message = envelope?.summary ?? ((result.stderr || result.stdout).trim().replace(/^crane: /, "") || `Crane could not remove ${id}.`);
  remember("remove selection", ok, message);
  record("FOXX_ACTION_RUN", { status: ok ? "OK" : "FAILED", failure_state: ok ? "NA" : failureOf(message), statement: ok ? "Selection removed." : "Selection removal refused.", panel_action: "REMOVE_SELECTION" });
  return { ok, message };
}

/**
 * Apply a link or unlink drawn on the graph to .crane/governance.yaml: validated and signed by
 * Crane like every governance change (restored when either fails), and undoable.
 * @param label what was done, for the activity list
 * @param edit the change, returning the new text and what it did
 * @returns whether it was kept, and what to tell the person
 */
async function editGraph(label: string, edit: (text: string) => { text: string; summary: string }): Promise<RunResult> {
  const checked = await checkCrane();
  if (checked.state !== "ok") return { ok: false, message: checked.message ?? "Crane cannot be used.", actions: CRANE_FIXES };
  let summary = "";
  const result = await writeGovernance((text) => {
    const changed = edit(text);
    summary = changed.summary;
    return changed.text;
  }, "governance updated");
  const told = result.ok ? { ...result, message: `${summary[0].toUpperCase()}${summary.slice(1)}.` } : result;
  remember(label, told.ok, told.message);
  record("FOXX_ACTION_RUN", { status: told.ok ? "OK" : "FAILED", failure_state: told.ok ? "NA" : failureOf(told.message), statement: told.ok ? "Graph edit kept." : "Graph edit refused.", panel_action: label.toUpperCase().replace(/ /g, "_") });
  return told;
}

/** The extension side of the Landscape panel. */
const panelHost: PanelHost = {
  /** Describe the repository and the last validation for the panel. */
  state(): PanelState {
    const ready = Boolean(root());
    const report = lastReport;
    return {
      ready,
      repository: path.basename(root() ?? gitFolder() ?? ""),
      crane: craneKnown ? { state: craneKnown.state, version: craneKnown.version, message: craneKnown.message } : undefined,
      generation: report?.generation,
      issues: report ? report.findings.filter((finding) => finding.severity === "HIGH" || finding.severity === "CRITICAL").length : undefined,
      undo: lastGovernanceText !== undefined,
      policies: ready ? policies().map((policy) => policy.name) : [],
      entities: ready
        ? entities(readGovernance())
            .filter((entity) => entity.kind !== "context_pack")
            .map((entity) => ({ kind: entity.kind as "zone" | "flow", id: entity.id, status: entity.status, description: entity.description }))
        : [],
      selections: ready ? loadRecords().map((record) => ({ id: record.id, label: `${record.operation}${record.name ? ` ${record.name}` : ""}`, policy: record.policy })) : [],
    };
  },
  run: async (action, values, selection, progress) => {
    const started = Date.now();
    let result: RunResult;
    try {
      result = await runAction(action, values, selection, stepper(progress));
    } catch (error) {
      result = { ok: false, message: (error as Error).message, actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] };
    }
    remember(action.replace(/_/g, " "), result.ok, result.message);
    record("FOXX_ACTION_RUN", {
      status: result.ok ? "OK" : "FAILED",
      failure_state: result.ok ? "NA" : failureOf(result.message),
      statement: result.ok ? "Panel action finished." : "Panel action failed.",
      panel_action: action.toUpperCase(),
      enforce_now: typeof values.enforce === "boolean" ? values.enforce : undefined,
      duration_ms: Date.now() - started,
    });
    return result;
  },
  command: async (id) => {
    if (id === "crane:download" || id === "crane:path") craneFix(id);
    else if (id === "crane:recheck") {
      craneChecked = undefined;
      craneWarned = false;
      const checked = await checkCrane();
      if (checked.state === "ok" && root()) await validate(true);
      updateStatus(lastReport);
    } else if (id === "open:governance") {
      const file = path.join(root() ?? "", ".crane", "governance.yaml");
      if (fs.existsSync(file)) await vscode.window.showTextDocument(vscode.Uri.file(file), { preview: false, viewColumn: vscode.ViewColumn.One });
    } else if (id === "open:output") output.show(true);
    else if (id === "open:problems") await vscode.commands.executeCommand("workbench.actions.view.problems");
  },
};

/** The extension side of the Landscape sidebar. */
const sidebarHost: SidebarHost = {
  /** Describe what the sidebar lists: governed entities, selections and their state. */
  state(): SidebarState {
    const ready = Boolean(root());
    let governed: ReturnType<typeof entities> = [];
    try {
      governed = ready ? entities(readGovernance()) : [];
    } catch {
      governed = [];
    }
    const rank: Record<string, number> = { CRITICAL: 0, HIGH: 1, MEDIUM: 2, LOW: 3 };
    return {
      ready,
      repository: path.basename(root() ?? gitFolder() ?? ""),
      crane: craneKnown ? { state: craneKnown.state, version: craneKnown.version, message: craneKnown.message } : undefined,
      generation: lastReport?.generation,
      valid: lastReport?.valid,
      policies: ready ? policies().map((policy) => policy.name) : [],
      selections: ready
        ? loadRecords().map((record) => {
            const span = spans[record.id];
            return { id: record.id, name: record.name, operation: record.operation, policy: record.policy, location: span ? `${span.path}:${span.start_line}-${span.end_line}` : null, outcome: outcomeOf(record.id) };
          })
        : [],
      entities: governed.filter((entity) => entity.kind !== "context_pack").map((entity) => ({ kind: entity.kind as "zone" | "flow", id: entity.id, status: entity.status, description: entity.description })),
      findings: (lastReport?.findings ?? [])
        .filter((finding) => finding.severity !== "LOW")
        .sort((a, b) => (rank[a.severity] ?? 9) - (rank[b.severity] ?? 9))
        .slice(0, 8)
        .map((finding) => ({ severity: finding.severity, code: finding.code, message: finding.message })),
      activity,
      graph: lastGraph
        ? {
            zones: lastGraph.nodes.filter((node) => node.kind === "zone").length,
            flows: lastGraph.nodes.filter((node) => node.kind === "flow").length,
            selections: lastGraph.nodes.filter((node) => node.kind === "selection").length,
            edges: lastGraph.edges.length,
            acyclic: lastGraph.acyclic,
            rejected: lastGraph.rejected.length,
          }
        : undefined,
      graphError,
      agents: busiest(lastGraph?.activity ?? []),
      live: liveContext && liveFresh(liveContext, Date.now())
        ? {
            agent: liveContext.agent,
            tool: liveContext.tool,
            at: liveContext.at,
            contexts: liveContext.contexts.map((context) => ({ kind: context.kind, name: context.name ?? context.id, lines: guidanceLines(context.text), path: context.locations[0]?.path, line: context.locations[0]?.start_line })),
          }
        : undefined,
    };
  },
  command: async (id, argument) => {
    if (id.startsWith("crane:")) await panelHost.command(id);
    else if (id === "foxx.menu") await vscode.commands.executeCommand("foxx.menu", "SIDEBAR");
    else await vscode.commands.executeCommand(id, argument);
  },
};

/**
 * Select a selection's lines in the editor, and optionally open the Landscape panel on them.
 * @param id selection id
 * @param open open the panel too
 */
async function revealSelection(id: string, open = false): Promise<void> {
  const span = spans[id];
  if (!span) {
    void vscode.window.showWarningMessage(`Landscape: Crane cannot find selection ${id} in the code (it is UNRESOLVED). Run 'Landscape: Validate Governance' for details.`);
    return;
  }
  const editor = await vscode.window.showTextDocument(vscode.Uri.file(path.join(root() ?? "", span.path)), { preview: false, viewColumn: vscode.ViewColumn.One });
  const end = Math.min(editor.document.lineCount - 1, Math.max(span.start_line - 1, span.end_line - 1));
  editor.selection = new vscode.Selection(span.start_line - 1, 0, end, editor.document.lineAt(end).text.length);
  editor.revealRange(editor.selection, vscode.TextEditorRevealType.InCenterIfOutsideViewport);
  if (open) await openPanel(undefined, "CODE_LENS");
}

/**
 * Run an action chosen in the Landscape panel, step by step: check Crane, then the action's own steps.
 * Nothing is written before Crane is known to support every step.
 * @param action action id (core/actions)
 * @param values the form's values
 * @param selection the selected code, when any
 * @param step step runner that reports progress
 * @returns whether it worked, what to tell the person, and follow-up buttons
 */
async function runAction(action: string, values: Record<string, string | boolean>, selection: SelectionInfo | undefined, step: Step = quietStep): Promise<RunResult> {
  /** A trimmed text value from the form, or empty. */
  const value = (key: string) => (typeof values[key] === "string" ? (values[key] as string).trim() : "");
  const lines = value("context").split(/\r?\n/).map((line) => line.trim()).filter(Boolean);
  /** The message of a failed Crane run, without the crane: prefix. */
  const failed = (result: { stdout: string; stderr: string }) => (result.stderr || result.stdout).trim().replace(/^crane: /, "");
  const checked = await step("crane", "Check Crane", () => checkCrane(), (status) => ({ ok: status.state === "ok", detail: status.state === "ok" ? `Crane ${status.version}${status.location ? " · " + status.location : ""}` : status.message }));
  if (checked.state !== "ok") return { ok: false, message: checked.message ?? "Crane cannot be used.", actions: CRANE_FIXES };
  const outcome = async (args: string[], success: string): Promise<RunResult> => {
    const result = await step("run", `crane ${args.join(" ")}`, () => crane(args), (result) => ({ ok: Boolean(result) && result!.code === 0, detail: result && result.code !== 0 ? failed(result) : undefined }));
    if (!result) return { ok: false, message: "Crane is not set up in this repository.", actions: [{ id: "setup", label: "Set up Crane", kind: "run" }] };
    if (result.code !== 0) return { ok: false, message: failed(result), actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] };
    await step("refresh", "Refresh selections and decorations", () => validate(true));
    return { ok: true, message: success };
  };
  const needSelection = (): RunResult | undefined => (!selection || selection.empty ? { ok: false, message: "Select the lines in the editor first." } : undefined);
  // What a zone or flow covers: the enclosing function when chosen and known, else the file
  const cover = (): Partial<Record<"symbols" | "files", string[]>> =>
    values.cover === "symbol" && selection?.symbol ? { symbols: [`${selection.file}:${selection.symbol}`] } : { files: [selection?.file ?? ""] };
  /** Write a governance change as one step of this action, so its progress and result are reported. */
  const governed = (change: (text: string) => string, summary: string) => writeGovernance(change, summary, step);
  switch (action) {
    case "preserve":
    case "target": {
      const missing = needSelection();
      if (missing || !selection) return missing ?? { ok: false, message: "" };
      const document = vscode.workspace.textDocuments.find((open) => open.uri.toString() === selection.uri);
      if (document?.isDirty) await step("save", `Save ${selection.file}`, () => Promise.resolve(document.save()));
      const operation = action === "preserve" ? "preserve" : "target";
      if (!lines.length) return { ok: false, message: "Write the context agents should receive for these lines." };
      const args = selectionArgs(operation, selection.file, selection.start, selection.end, { context: lines.join(" "), policy: value("policy") || undefined, changeType: value("changeType") || undefined, name: value("name") || undefined });
      const result = await step("run", `crane ${args[0]} ${selection.file} lines ${selection.start}-${selection.end}`, () => crane(args), (result) => ({ ok: Boolean(result) && result!.code === 0 && Boolean(selectionIdFrom(result!.stdout)), detail: result && selectionIdFrom(result.stdout) ? "selection " + selectionIdFrom(result.stdout) : result ? failed(result) : undefined }));
      if (!result) return { ok: false, message: "Crane is not set up in this repository." };
      const id = selectionIdFrom(result.stdout);
      if (result.code !== 0 || !id) return { ok: false, message: failed(result), actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] };
      await step("refresh", "Refresh selections and decorations", () => validate(true));
      return { ok: true, message: `${operation === "preserve" ? "Preserved" : "Targeted"} ${selection.file} lines ${selection.start}-${selection.end} as ${id}. Crane inserted its anchor comments; commit them with .crane.` };
    }
    case "zone": {
      const missing = needSelection();
      if (missing) return missing;
      const id = value("id");
      const zone: ZoneInput = { id, parent: value("parent") || undefined, description: value("description"), criticality: value("criticality") as ZoneInput["criticality"], autonomy_ceiling: value("ceiling") as ZoneInput["autonomy_ceiling"], selectors: cover() };
      return governed((text) => {
        let next = addZone(text, zone);
        if (lines.length) next = addContext(next, "zone", id, lines);
        return values.enforce ? activateEntity(next, "zone", id) : next;
      }, `zone ${id} created${values.enforce ? " and enforced" : " as a proposal"}, autonomy ceiling ${zone.autonomy_ceiling}${lines.length ? `, with ${lines.length} line${lines.length === 1 ? "" : "s"} of context` : ""}`);
    }
    case "flow": {
      const id = value("id");
      const entry = value("entry");
      if (!entry) return { ok: false, message: "Give the flow an entry point (path:function)." };
      if (!lines.length) return { ok: false, message: "Every flow needs context: write at least one line of guidance." };
      const ceiling = value("ceiling") as ZoneInput["autonomy_ceiling"];
      return governed((text) => {
        let next = addFlow(text, { id, description: value("description"), criticality: value("criticality") as ZoneInput["criticality"], autonomy_ceiling: ceiling, entry_points: [entry] });
        next = addContext(next, "flow", id, lines);
        return values.enforce ? activateEntity(next, "flow", id) : next;
      }, `flow ${id} created from ${entry}${values.enforce ? " and enforced" : " as a proposal"}, autonomy ceiling ${ceiling}`);
    }
    case "context": {
      const [kind, id] = value("target").split(":");
      if (!id) return { ok: false, message: "Choose a zone or flow." };
      if (!lines.length) return { ok: false, message: "Write at least one line of context." };
      return governed((text) => addContext(text, kind as "zone" | "flow", id, lines), `context added to ${kind} ${id}; the agent receives it whenever a tool call touches that code`);
    }
    case "zone_attach": {
      const missing = needSelection();
      if (missing) return missing;
      const zone = value("zone");
      if (!zone) return { ok: false, message: "Choose a zone." };
      const [kind, target] = Object.entries(cover())[0] as ["symbols" | "files", string[]];
      return governed((text) => attachToZone(text, zone, kind, target[0]), `${target[0]} added to zone ${zone}`);
    }
    case "undo": {
      const previous = lastGovernanceText;
      if (previous === undefined) {
        record("FOXX_GOVERNANCE_UNDONE", { status: "NOTHING_TO_UNDO", statement: "No governance change to undo." });
        return { ok: false, message: "There is no governance change to undo in this window." };
      }
      const result = await governed(() => previous, "the last governance change was undone");
      if (result.ok) {
        record("FOXX_GOVERNANCE_UNDONE", { status: "UNDONE", statement: "Last governance change undone and signed." });
        lastGovernanceText = undefined;
        return { ...result, actions: [{ id: "open:governance", label: "Open governance.yaml", kind: "command" }] };
      }
      return result;
    }
    case "policy_context": {
      const file = selection?.file;
      if (!file) return { ok: false, message: "Open the file to attach first." };
      const policy = value("policy") || policies()[0]?.name;
      if (!policy) return { ok: false, message: "Create a policy first." };
      return outcome(["add", "policy-context", "file", file, "policy", policy], `${file} attached as context of policy ${policy}.`);
    }
    case "policy": {
      const name = value("name");
      const error = checkName(name);
      if (error) return { ok: false, message: `Policy name: ${error}` };
      const file = value("file") || name.toLowerCase();
      return outcome(["create", "policy", name, file], `Policy ${name} created in .crane/policies/${file}.crane.`);
    }
    case "move":
      if (!value("selection") || !value("policy")) return { ok: false, message: "Choose a selection and the policy to move it to." };
      return outcome(["add", "policy", value("policy"), "marker", value("selection")], `${value("selection")} moved to policy ${value("policy")}.`);
    case "checkpoint": {
      const error = checkName(value("name"));
      if (error) return { ok: false, message: `Checkpoint name: ${error}` };
      return outcome(["checkpoint", value("name")], `Checkpoint ${value("name")} recorded: the current commit is now trusted.`);
    }
    case "hooks":
      return outcome(["agent", "install", "--profile", value("profile") || "claude"], `Hooks installed for ${value("profile") === "codex" ? "Codex" : "Claude Code"}; Crane now checks every tool call.`);
    case "setup":
      await step("run", "Connect to GitHub and run crane init", () => setUp());
      return root() ? { ok: true, message: "Crane is set up in this repository." } : { ok: false, message: "Setup did not finish; see the Landscape output.", actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] };
    case "validate": {
      const report = await step("run", "crane validate", () => validate(true), (report) => ({ ok: Boolean(report), detail: report ? `generation ${report.generation}` : undefined }));
      if (!report) return { ok: false, message: "Validation did not run; see the Landscape output.", actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] };
      const errors = report.findings.filter((finding) => finding.severity === "HIGH" || finding.severity === "CRITICAL");
      return { ok: errors.length === 0, message: errors.length ? `${errors.length} validation error${errors.length === 1 ? "" : "s"}: ${errors.slice(0, 3).map((finding) => finding.message).join("; ")}` : `Governance is valid (generation ${report.generation}, ${report.findings.length} finding${report.findings.length === 1 ? "" : "s"}).`, actions: report.findings.length ? [{ id: "open:problems", label: "Open Problems", kind: "command" }] : undefined };
    }
    case "test": {
      const passed = await step("run", "crane test .", () => test());
      return passed === undefined ? { ok: false, message: "crane test did not produce a report; see the Landscape output.", actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] }
        : { ok: passed, message: passed ? "Every policy passes." : "Some policies fail; failures are shown as problems.", actions: passed ? undefined : [{ id: "open:problems", label: "Open Problems", kind: "command" }] };
    }
    case "graph":
    case "connect":
      await step("open", action === "graph" ? "Open the governance graph" : "Open the graph to connect zones", () => Promise.resolve(vscode.commands.executeCommand("foxx.openGraph", action === "connect" ? "connect" : undefined)));
      return { ok: true, message: action === "graph" ? "The governance graph is open beside the editor." : "Click zones in the graph, in execution order, then Create flow." };
    case "anchor": {
      await step("open", "Continue in the Attach meaning prompts", () => Promise.resolve(vscode.commands.executeCommand("foxx.attachMeaning")));
      return { ok: true, message: "Answer the prompts; the draft and what it changes are shown before it is saved." };
    }
    case "brick_create":
    case "brick_attach":
    case "brick_preview":
    case "brick_agents":
    case "control": {
      const command = { brick_create: "foxx.bricks.create", brick_attach: "foxx.bricks.attach", brick_preview: "foxx.bricks.preview", brick_agents: "foxx.runControl", control: "foxx.runControl" }[action];
      await step("open", "Continue in the Bricks prompts", () => Promise.resolve(vscode.commands.executeCommand(command, action === "brick_agents" ? "brick" : undefined)));
      return { ok: true, message: "Follow the prompts; signing changes are previewed before they are applied." };
    }
    case "status":
      await step("run", "crane policy status", () => Promise.resolve(vscode.commands.executeCommand("foxx.policyStatus")));
      return { ok: true, message: "Policy status is in the Landscape output.", actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }] };
    default:
      return { ok: false, message: `Unknown action ${action}.` };
  }
}

/**
 * Show the repository's state in the status bar.
 * @param report the latest validation, when there is one
 */
function updateStatus(report?: ValidateReport): void {
  if (craneKnown && craneKnown.state !== "ok") {
    status.text = craneKnown.state === "missing" ? "$(error) Landscape: Crane not found" : `$(error) Landscape: update Crane${craneKnown.version ? " (" + craneKnown.version + ")" : ""}`;
    status.tooltip = craneKnown.message;
  } else if (!root()) {
    status.text = "$(shield) Landscape: set up";
    status.tooltip = "Crane is not set up in this repository. Click to set it up.";
  } else if (!report) {
    status.text = "$(shield) Landscape";
    status.tooltip = "Landscape actions";
  } else {
    const errors = report.findings.filter((finding) => finding.severity === "HIGH" || finding.severity === "CRITICAL").length;
    const ids = Object.keys(report.selections);
    const failing = ids.filter((id) => outcomeOf(id) === "FAIL" || outcomeOf(id) === "UNRESOLVED").length;
    const passing = ids.filter((id) => outcomeOf(id) === "PASS").length;
    status.text = errors || failing ? `$(warning) Landscape${failing ? ` $(error) ${failing}` : ""}${errors ? ` $(warning) ${errors}` : ""}` : `$(shield) Landscape${passing ? ` $(pass) ${passing}` : ""}`;
    const tooltip = new vscode.MarkdownString(
      `**Landscape** · generation ${report.generation}\n\n` +
        `| | |\n|---|---|\n| Selections | ${ids.length} |\n| Passing | ${passing} |\n| Failing or unresolved | ${failing} |\n| Validation errors | ${errors} |\n\n` +
        "[Open the overview](command:foxx.openSidebar) · [Test policies](command:foxx.test) · [Validate](command:foxx.validate)",
    );
    tooltip.isTrusted = true;
    status.tooltip = tooltip;
  }
  status.show();
  FoxxPanel.update();
  FoxxSidebar.update();
}


const preserveDecoration = vscode.window.createTextEditorDecorationType({
  backgroundColor: new vscode.ThemeColor("diffEditor.unchangedRegionBackground"),
  isWholeLine: true,
  overviewRulerColor: new vscode.ThemeColor("charts.green"),
  overviewRulerLane: vscode.OverviewRulerLane.Left,
});
const targetDecoration = vscode.window.createTextEditorDecorationType({
  backgroundColor: new vscode.ThemeColor("editor.wordHighlightBackground"),
  isWholeLine: true,
  overviewRulerColor: new vscode.ThemeColor("charts.yellow"),
  overviewRulerLane: vscode.OverviewRulerLane.Left,
});

/**
 * Return the repository root (the first workspace folder containing .crane).
 * @returns root path, or undefined
 */
function root(): string | undefined {
  return vscode.workspace.workspaceFolders?.map((folder) => folder.uri.fsPath).find((folder) => fs.existsSync(path.join(folder, ".crane")));
}

/**
 * Return the first open workspace folder that is a Git repository (for setting Crane up).
 * @returns folder path, or undefined
 */
function gitFolder(): string | undefined {
  return vscode.workspace.workspaceFolders?.map((folder) => folder.uri.fsPath).find((folder) => fs.existsSync(path.join(folder, ".git")));
}

/**
 * Run Crane in a directory and log the invocation and its output.
 * @param directory working directory
 * @param args arguments
 * @param input answers to Crane's questions, one per line
 * @returns result
 */
async function craneIn(directory: string, args: string[], input = "") {
  output.appendLine(`$ crane ${args.join(" ")}`);
  const result = await runCrane(executable(), directory, args, input);
  if (result.stdout.trim()) output.appendLine(result.stdout.trimEnd());
  if (result.stderr.trim()) output.appendLine(result.stderr.trimEnd());
  return result;
}

async function flowReading() {
  const dir = root();
  if (!dir) return;
  const ids = entities(readGovernance()).filter(e => e.kind === "flow").map(e => e.id);
  if (!ids.length) return void vscode.window.showInformationMessage("Create a Flow in Landscape first.");
  const flow = await vscode.window.showQuickPick(ids, {title:"Crane Flows · Choose a flow"});
  if (!flow) return;
  const choice = await vscode.window.showQuickPick(["Connect files","Text","Verified link","PDF document","Other file"],{title:flow+" · Add to flow"});
  if (!choice) return;
  const args = ["flow","context","add",flow,"--required"];
  if (choice==="Text" || choice==="Verified link") {
    const link = choice==="Verified link";
    const value = await vscode.window.showInputBox({title:link?"HTTPS link you have verified":"Required reading",ignoreFocusOut:true});
    if (!value?.trim()) return;
    args.push("--kind",link?"link":"note","--value",value.trim());
    if (link) {
      const passage = await vscode.window.showInputBox({title:"Paste the passage you verified at this link"});
      if (!passage?.trim()) return;
      args.push("--excerpt",passage.trim());
    }
  } else {
    const connect = choice==="Connect files";
    const files = await vscode.window.showOpenDialog({defaultUri:vscode.Uri.file(dir),canSelectMany:connect,filters:choice==="PDF document"?{PDF:["pdf"]}:undefined});
    if (!files?.length) return;
    const paths = files.map(uri=>path.relative(dir,uri.fsPath).replace(/\\/g,"/"));
    if (paths.some(p=>p.startsWith("../") || p.startsWith(".crane/") || p.startsWith(".git/") || /[:*?\[\]{}]/.test(p))) {
      return void vscode.window.showErrorMessage("Choose ordinary project files inside this repository.");
    }
    if (connect) {
      if (await vscode.window.showWarningMessage("Connect to "+flow+"?",{modal:true,detail:paths.join("\n")},"Sign")!=="Sign") return;
      const result=await writeGovernance(text=>paths.reduce((yaml,file)=>attachToFlow(yaml,flow,"include",file),text),"Connected files to "+flow);
      if (!result.ok) void vscode.window.showErrorMessage(result.message);
      else void vscode.window.showInformationMessage(result.message);
      return;
    }
    args.push("--kind","file","--file",paths[0]);
    const source=await vscode.window.showQuickPick(["Use a reviewed passage","Extract all text locally"],{title:paths[0]});
    if (!source) return;
    if (source.startsWith("Extract")) args.push("--extract");
    else {
      const body=await vscode.window.showInputBox({title:"Required passage from the document"});
      if (!body?.trim()) return;
      args.push("--excerpt",body.trim());
    }
  }
  const title=await vscode.window.showInputBox({title:"Name this reading"});
  if (!title?.trim()) return;
  const confirm=await vscode.window.showWarningMessage("Require "+title+" for "+flow+"?",{modal:true,detail:"The text will be saved in signed repository metadata. Agents must retrieve it before editing. Only include material safe to share."},"Sign");
  if (!confirm) return;
  const result=await crane([...args,"--title",title.trim()]);
  if (!result) return;
  if (result.code!==0) return void vscode.window.showErrorMessage(result.stderr || result.stdout);
  void vscode.window.showInformationMessage("Saved required reading for "+flow);
  await refreshGraph();
}

interface AgentReview {
  session: string;
  agent: string;
  decision?: string;
  review: {
    targets: string[]; verdict: string; calls: number; changes: number; grievances: number;
    suggestion?: string; potentially_unnecessary?: number;
    findings?: {kind:string; event:string; previous?:string}[];
  };
}

async function reviewAgentActions() {
  const result = await crane(["review", "list"]);
  if (!result) return;
  if (result.code !== 0) return void vscode.window.showErrorMessage(result.stderr || "Cannot load reviews.");
  const rows: AgentReview[] = JSON.parse(result.stdout);
  if (!rows.length) return void vscode.window.showInformationMessage("No completed agent sessions.");
  const pick = await vscode.window.showQuickPick(rows.map(row => ({
    label: row.agent + " · " + row.review.verdict,
    description: row.session + " · " + (row.decision || "pending"),
    detail: row.review.targets.join(", "), row
  })), {title:"Agent evaluations",matchOnDetail:true});
  if (!pick) return;
  const {review:r,session} = pick.row;
  const content = [
    session, r.targets.join(", "),
    r.calls+" calls · "+r.changes+" changes · "+r.grievances+" grievances",
    (r.potentially_unnecessary || 0)+" possibly unnecessary calls",
    ...(r.findings || []).map(f=>f.kind+" · "+[f.previous,f.event].filter(Boolean).join(" → ")),
    "", r.suggestion || "", "", "Full report", JSON.stringify(pick.row,null,2)
  ].join("\n");
  await vscode.window.showTextDocument(await vscode.workspace.openTextDocument({content, language:"plaintext"}),{preview:true});
  if (!r.targets.length) return;
  const action = await vscode.window.showQuickPick(["Review lesson","Reject guidance"],{title:"Guidance for "+pick.row.agent});
  if (!action) return;
  const approve=action==="Review lesson";
  const lesson=approve ? await vscode.window.showInputBox({title:"Edit before approval",value:r.suggestion}) : undefined;
  if (approve && !lesson?.trim()) return;
  const confirm=approve?"Approve":"Reject";
  if (await vscode.window.showWarningMessage(confirm+" guidance for "+r.targets.join(", ")+"?",{modal:true},confirm)!==confirm) return;
  const saved=await crane(["review",approve?"approve":"reject",session,...(lesson?[lesson]:[])]);
  if (saved?.code===0) void vscode.window.showInformationMessage("Agent review recorded.");
  else if (saved) void vscode.window.showErrorMessage(saved.stderr || "Could not record the decision.");
}

/** Run Crane in this repository after checking the configured executable. */
async function crane(args: string[], input = "") {
  const directory = root();
  if (!directory) {
    vscode.window.showErrorMessage("Landscape: Crane is not set up in this folder; run 'Landscape: Set Up Crane in This Repository'.");
    return undefined;
  }
  const checked = await checkCrane();
  if (checked.state !== "ok") {
    void warnCrane(checked);
    return { code: 126, stdout: "", stderr: checked.message ?? "Crane cannot be used." };
  }
  return craneIn(directory, args, input);
}

/**
 * Run a Crane command that changes governance, report its outcome, and refresh the views.
 * @param args arguments
 * @param success message shown when it succeeds
 * @returns whether it succeeded
 */
async function change(args: string[], success: string): Promise<boolean> {
  const result = await crane(args);
  if (!result || result.code === 126) return false;
  if (result.code !== 0) {
    const message = (result.stderr || result.stdout).trim().replace(/^crane: /, "");
    remember(`crane ${args[0]}`, false, message);
    vscode.window.showErrorMessage(`Landscape: ${message}`);
    return false;
  }
  remember(`crane ${args[0]}`, true, success);
  vscode.window.showInformationMessage(`Landscape: ${success}`);
  await validate(true);
  return true;
}

/**
 * Read the clone's origin remote.
 * @param directory repository
 * @returns the remote URL, or undefined
 */
function originRemote(directory: string): Promise<string | undefined> {
  return new Promise((resolve) => {
    execFile("git", ["remote", "get-url", "origin"], { cwd: directory, windowsHide: true }, (error, stdout) => resolve(error ? undefined : String(stdout).trim()));
  });
}

/**
 * Set Crane up in the open repository: connect the clone to its GitHub remote, then 'crane init'.
 * A new repository gets its owner key and a "baseline" checkpoint; joining a repository that is
 * already set up shows the owner key's fingerprint and trusts it only after the person confirms
 * (the same for accepting another admin's signed rules after a merge). Then offers the agent hooks.
 */
async function setUp(): Promise<void> {
  const checked = await checkCrane();
  if (checked.state !== "ok") {
    void warnCrane(checked);
    return;
  }
  const directory = root() ?? gitFolder();
  if (!directory) {
    vscode.window.showErrorMessage("Landscape: open the folder of a Git repository (a clone of a GitHub repository) first.");
    return;
  }
  const connect = repoArgs((await originRemote(directory)) ?? "");
  if (!connect) {
    record("FOXX_SETUP", { status: "FAILED", failure_state: "NO_REMOTE", statement: "No GitHub origin remote." });
    vscode.window.showErrorMessage("Landscape: this repository has no GitHub 'origin' remote (HTTPS or SSH). Add one with 'git remote add origin URL'.");
    return;
  }
  const fresh = !fs.existsSync(path.join(directory, ".crane", "registry.json"));
  /** Record a failed setup and show the error. */
  const fail = (result: { code: number; stdout: string; stderr: string }) => {
    record("FOXX_SETUP", { status: "FAILED", failure_state: result.code === 127 ? "CRANE_MISSING" : "GIT", statement: "Crane setup failed.", role: fresh ? "OWNER" : "MEMBER" });
    return vscode.window.showErrorMessage(`Landscape: ${(result.stderr || result.stdout).trim().replace(/^crane: /, "")}`);
  };
  const connected = await craneIn(directory, connect);
  if (connected.code !== 0) return void fail(connected);
  let initialized = await craneIn(directory, ["init"], "n\n");
  const asked = confirmation(initialized.stdout + initialized.stderr);
  if (asked) {
    const message =
      asked === "trust_owner"
        ? `This repository's rules are signed by the owner key\n\n${ownerKey(initialized.stdout) ?? "(see the Landscape output)"}\n\nTrust it only if it matches the key the owner sees with 'crane admin list'. Until it is trusted, agent changes stay blocked.`
        : "The signed rules differ from the version this machine last signed. This is expected after merging another admin's change. Accept the current signed rules?";
    const answer = await ui().confirm(asked === "trust_owner" ? "trust the owner key of this repository?" : "accept the current signed rules?", message, asked === "trust_owner" ? "Trust owner key" : "Accept rules");
    if (!answer) {
      record("FOXX_SETUP", { status: "CANCELLED", failure_state: "OWNER_DECLINED", statement: "Person declined the signed rules.", role: "MEMBER" });
      vscode.window.showInformationMessage("Landscape: nothing changed.");
      return;
    }
    initialized = await craneIn(directory, ["init"], "y\n");
  }
  if (initialized.code !== 0) return void fail(initialized);
  if (fresh) {
    const checkpoint = await craneIn(directory, ["checkpoint", "baseline"]);
    if (checkpoint.code !== 0) return void fail(checkpoint);
  }
  await vscode.commands.executeCommand("setContext", "foxx.ready", true);
  record("FOXX_SETUP", { status: "OK", statement: fresh ? "Crane set up; owner key created." : "Joined the repository's signed rules.", role: fresh ? "OWNER" : "MEMBER" });
  await validate(true);
  tree.refresh();
  const hooks = await vscode.window.showInformationMessage(
    fresh ? "Landscape: Crane is set up (owner key created, baseline checkpoint recorded). Commit the .crane folder, then install the agent hooks:" : "Landscape: this machine now verifies the repository's rules. Install the agent hooks:",
    "Claude Code",
    "Codex",
    "Copilot CLI",
    "Gemini CLI",
  );
  if (hooks) {
    const profiles: Record<string, "claude" | "codex" | "copilot" | "gemini"> = {
      "Claude Code": "claude",
      Codex: "codex",
      "Copilot CLI": "copilot",
      "Gemini CLI": "gemini",
    };
    const profile = profiles[hooks];
    if (profile) await installHooks(profile);
  }
}

/**
 * Install the Crane hooks for an agent.
 * @param kind agent profile, or undefined to ask
 */
async function installHooks(kind?: "claude" | "codex" | "copilot" | "gemini"): Promise<void> {
  const profile = kind ?? (await pick(["claude", "codex", "copilot", "gemini"] as const, "Which agent?"));
  if (!profile) return;
  const name = { claude: "Claude Code", codex: "Codex", copilot: "GitHub Copilot CLI", gemini: "Gemini CLI" }[profile];
  await change(["agent", "install", "--profile", profile], `hooks installed for ${name}; Crane now checks every tool call.`);
}

/** Record HEAD as a trusted checkpoint. */
async function createCheckpoint(): Promise<void> {
  const name = await ui().input({ title: "Create a checkpoint", prompt: "Checkpoint name", help: "Records the current commit as trusted.", value: `checkpoint-${new Date().toISOString().slice(0, 10)}`, button: "Create checkpoint", validate: (value) => checkName(value) });
  if (!name) return;
  await change(["checkpoint", name], `checkpoint ${name} recorded.`);
}

/** Connect zones: open the graph, where zones are linked by dragging (nothing to type). */
async function connectZonesFlow(): Promise<void> {
  FoxxGraph.show(extensionUri, graphHost, true);
}

/** Open the first governed source file for a zone or flow in the editor. */
async function openGovernanceEntity(kind: "zone" | "flow", id: string): Promise<void> {
  const directory = root();
  if (!directory) return;
  try {
    const candidates = sourcePaths(readGovernance(), kind, id);
    for (const candidate of candidates) {
      const absolute = path.resolve(directory, candidate);
      const relative = path.relative(directory, absolute);
      if (relative.startsWith("..") || path.isAbsolute(relative)) continue;
      const patterns = candidate.includes("*") || candidate.includes("?") || candidate.includes("{")
        ? [candidate]
        : [candidate, `${candidate.replace(/[\\/]+$/, "")}/**`];
      let uri: vscode.Uri | undefined;
      for (const pattern of patterns) {
        const matches = await vscode.workspace.findFiles(new vscode.RelativePattern(directory, pattern), undefined, 1);
        if (matches[0]) { uri = matches[0]; break; }
      }
      uri = uri ?? (fs.existsSync(absolute) && fs.statSync(absolute).isFile() ? vscode.Uri.file(absolute) : undefined);
      if (uri) {
        await vscode.window.showTextDocument(uri, { preview: false, viewColumn: vscode.ViewColumn.One });
        return;
      }
    }
    const governance = vscode.Uri.file(path.join(directory, ".crane", "governance.yaml"));
    if (fs.existsSync(governance.fsPath)) {
      await vscode.window.showTextDocument(governance, { preview: false, viewColumn: vscode.ViewColumn.One });
      void vscode.window.showInformationMessage(`Landscape: ${kind} '${id}' has no resolvable source file; opened its governance definition.`);
    }
  } catch (error) {
    void vscode.window.showErrorMessage(`Landscape: could not open ${kind} '${id}': ${(error as Error).message}`);
  }
}

/** Create a policy in a new or existing policy file. */
async function createPolicy(): Promise<void> {
  const existing = policies().map((policy) => policy.name.toLowerCase());
  const name = await ui().input({
    title: "Create a policy",
    prompt: "Policy name",
    button: "Next",
    validate: (value) => checkName(value) ?? (existing.includes(value.toLowerCase()) ? "a policy with this name exists" : undefined),
  });
  if (!name) return;
  const file = await ui().input({ title: `Create policy ${name}`, prompt: "Policy file in .crane/policies", help: "Without the .crane extension; a new file is created when it does not exist.", value: name.toLowerCase(), button: "Create policy", validate: (value) => checkName(value) });
  if (!file) return;
  await change(["create", "policy", name, file], `policy ${name} created in .crane/policies/${file}.crane. Add lines to it with 'Landscape: Create Selection Contract'.`);
}

/** Move a selection's statement to another policy. */
async function moveToPolicy(): Promise<void> {
  const choice = await ui().pick({
    title: "Move which selection to another policy?",
    items: loadRecords().map((record) => ({ label: record.id, description: `${record.operation}${record.name ? ` · ${record.name}` : ""}`, detail: `in policy ${record.policy}`, value: { label: record.id, record } })),
  });
  if (!choice) return;
  const target = await pick(policies().map((policy) => policy.name).filter((name) => name !== choice.record.policy), `Move ${choice.label} to which policy?`);
  if (!target) return;
  await change(["add", "policy", target, "marker", choice.label], `${choice.label} moved to policy ${target}.`);
}

/**
 * Convert an absolute path to a repository-relative one with '/' separators.
 * @param file absolute path
 * @returns relative path
 */
function relative(file: string): string {
  return path.relative(root() ?? "", file).split(path.sep).join("/");
}

/**
 * Load the policies of .crane/policies.
 * @returns policies
 */
function policies(): Policy[] {
  const directory = path.join(root() ?? "", ".crane", "policies");
  if (!fs.existsSync(directory)) return [];
  return fs
    .readdirSync(directory)
    .filter((name) => name.endsWith(".crane"))
    .flatMap((name) => parsePolicies(`.crane/policies/${name}`, fs.readFileSync(path.join(directory, name), "utf8")));
}

/**
 * Load the selection records of the registry.
 * @returns records
 */
function loadRecords(): RegistryRecord[] {
  try {
    const registry = JSON.parse(fs.readFileSync(path.join(root() ?? "", ".crane", "registry.json"), "utf8"));
    return registry.selections ?? [];
  } catch {
    return [];
  }
}

/**
 * Turn findings and failing commands into editor diagnostics.
 * @param findings findings
 * @param commands command results
 */
function publish(findings: Finding[], commands: CommandResult[]): void {
  diagnostics.clear();
  const byFile = new Map<string, vscode.Diagnostic[]>();
  /** Add a diagnostic for a file. */
  const add = (file: string, range: vscode.Range, message: string, severity: vscode.DiagnosticSeverity, code: string) => {
    const diagnostic = new vscode.Diagnostic(range, message, severity);
    diagnostic.source = "crane";
    diagnostic.code = code;
    byFile.set(file, [...(byFile.get(file) ?? []), diagnostic]);
  };
  /** The editor range of a selection span, or the top of the file when it has none. */
  const rangeOf = (span: Span | null | undefined) => (span ? new vscode.Range(Math.max(0, span.start_line - 2), 0, Math.max(0, span.end_line), 0) : new vscode.Range(0, 0, 0, 0));
  for (const finding of findings.filter((finding) => finding.severity !== "LOW")) {
    const span = finding.selection ? spans[finding.selection] : undefined;
    const file = span?.path ?? finding.path ?? ".crane/registry.json";
    const severity = finding.severity === "MEDIUM" ? vscode.DiagnosticSeverity.Warning : vscode.DiagnosticSeverity.Error;
    add(file, rangeOf(span), finding.message, severity, finding.code);
  }
  for (const command of commands.filter((command) => command.outcome === "FAIL" || command.outcome === "UNRESOLVED")) {
    const file = command.location?.path ?? command.file;
    add(file, rangeOf(command.location), `${command.operation} ${command.id} (${command.policy}): ${command.message}`, vscode.DiagnosticSeverity.Error, command.outcome);
  }
  for (const [file, list] of byFile) diagnostics.set(vscode.Uri.file(path.join(root() ?? "", file)), list);
}

/**
 * Validate with Crane and refresh selections, decorations, and diagnostics.
 * @param quiet do not show a message
 * @returns the report, or undefined
 */
async function validate(quiet = false): Promise<ValidateReport | undefined> {
  const result = await crane(["validate", "--json"]);
  if (!result) return undefined;
  // Crane cannot be used: the person was told once, and the status bar says so
  if (result.code === 126) return undefined;
  const report = parseJson<ValidateReport>(result);
  if (!report) {
    vscode.window.showErrorMessage(`Landscape: crane validate failed: ${result.stderr.trim() || "no JSON output"}`);
    return undefined;
  }
  lastReport = report;
  spans = report.selections;
  records = loadRecords();
  updateStatus(report);
  publish(report.findings, []);
  decorateAll();
  tree.refresh();
  void refreshGraph();
  if (!quiet) {
    vscode.window.showInformationMessage(report.valid ? `Landscape: governance valid (generation ${report.generation})` : `Landscape: ${report.findings.filter((finding) => finding.severity === "HIGH" || finding.severity === "CRITICAL").length} validation errors`);
  }
  return report;
}

/**
 * Run the policy tests and show failures as diagnostics.
 */
async function test(): Promise<boolean | undefined> {
  const result = await crane(["test", ".", "--json"]);
  if (result?.code === 126) return undefined;
  const report = result && parseJson<TestReport>(result);
  if (!report) {
    vscode.window.showErrorMessage("Landscape: crane test did not produce a report; see the Landscape output.");
    return undefined;
  }
  const commands = report.policies.flatMap((policy) => policy.commands);
  outcomes.clear();
  for (const command of commands) outcomes.set(command.id, command.outcome);
  publish(report.findings, commands);
  codeLenses.refresh();
  tree.refresh();
  updateStatus(lastReport);
  remember("test policies", report.passed, report.passed ? "Every policy passes." : `${report.policies.filter((policy) => !policy.passed).length} policies fail.`);
  vscode.window.showInformationMessage(`Landscape: ${report.passed ? "all policies pass" : `${report.policies.filter((policy) => !policy.passed).length} policies fail`}`);
  return report.passed;
}

/**
 * Decorate the selections of every visible editor (decorations never change the file).
 */
const scopeLabel = vscode.window.createTextEditorDecorationType({
  after: { margin: "0 0 0 2em", color: new vscode.ThemeColor("editorCodeLens.foreground") },
});
function decorateAll(): void {
  for (const editor of vscode.window.visibleTextEditors) {
    const file = relative(editor.document.uri.fsPath);
    /** The decorated ranges of this editor's selections of one operation. */
    const ranges = (operation: "preserve" | "target") =>
      records
        .filter((record) => record.operation === operation && spans[record.id]?.path === file)
        .map((record) => {
          const span = spans[record.id] as Span;
          return {
            range: new vscode.Range(span.start_line - 1, 0, Math.max(span.start_line - 1, span.end_line - 1), 0),
            hoverMessage: `${operation} ${record.id}${record.name ? ` "${record.name}"` : ""} · policy ${record.policy}${record.change_type ? ` · ${record.change_type}` : ""}`,
          };
        });
    editor.setDecorations(preserveDecoration, ranges("preserve"));
    editor.setDecorations(targetDecoration, ranges("target"));
    const scopes = (lastGraph?.nodes ?? []).filter(node =>
      (node.kind === "zone" || node.kind === "flow") && node.paths?.includes(file));
    const names = scopes.map(node => node.kind + " · " + node.name + " (" + node.ceiling + ", " + node.status + ")");
    editor.setDecorations(scopeLabel, names.length ? [{
      range: editor.document.lineAt(0).range,
      hoverMessage: names.join("\n\n"),
      renderOptions: { after: { contentText: names.slice(0, 2).join("   |   ") + (names.length > 2 ? " +" + (names.length - 2) : "") } },
    }] : []);
  }
}

/** CodeLens above each selection with its operation, policy, and last test outcome. */
class SelectionLenses implements vscode.CodeLensProvider {
  private readonly changed = new vscode.EventEmitter<void>();
  readonly onDidChangeCodeLenses = this.changed.event;

  /** Ask VS Code to recompute the lenses. */
  refresh(): void {
    this.changed.fire();
  }

  /**
   * Provide lenses for a document.
   * @param document document
   * @returns lenses
   */
  provideCodeLenses(document: vscode.TextDocument): vscode.CodeLens[] {
    if (!vscode.workspace.getConfiguration("foxx").get<boolean>("codeLens", true)) return [];
    const file = relative(document.uri.fsPath);
    return records
      .filter((record) => spans[record.id]?.path === file)
      .map((record) => {
        const span = spans[record.id] as Span;
        const outcome = outcomes.get(record.id);
        const at = new vscode.Range(Math.max(0, span.start_line - 2), 0, Math.max(0, span.start_line - 2), 0);
        const glyph = outcome === "PASS" ? "$(pass-filled)" : outcome === "FAIL" || outcome === "UNRESOLVED" ? "$(error)" : record.operation === "preserve" ? "$(shield)" : "$(target)";
        return [
          new vscode.CodeLens(at, { title: `${glyph} ${record.operation}${record.name ? ` "${record.name}"` : ""} · ${record.id} · ${record.policy}${outcome ? ` · ${outcome}` : " · not tested"}`, command: "foxx.test", tooltip: "Run every policy's tests" }),
          new vscode.CodeLens(at, { title: "Open in Landscape", command: "foxx.revealSelection", arguments: [record.id, true], tooltip: "Select these lines and open the Landscape panel" }),
        ];
      })
      .flat();
  }
}

/** Hover over a selection's lines: what it is, where, its last outcome, and links to act on it. */
class SelectionHovers implements vscode.HoverProvider {
  /**
   * Describe the selection under the pointer.
   * @param document document
   * @param position pointer
   * @returns hover, or undefined outside every selection
   */
  provideHover(document: vscode.TextDocument, position: vscode.Position): vscode.Hover | undefined {
    const file = relative(document.uri.fsPath);
    const line = position.line + 1;
    // Nested selections all cover the line: show each, the innermost first
    const covering = records
      .filter((record) => {
        const span = spans[record.id];
        return span?.path === file && line >= span.start_line && line <= span.end_line;
      })
      .sort((a, b) => {
        const left = spans[a.id] as Span, right = spans[b.id] as Span;
        return left.end_byte - left.start_byte - (right.end_byte - right.start_byte) || right.start_byte - left.start_byte;
      });
    if (!covering.length) return undefined;
    const sections = covering.map((record, index) => {
      const span = spans[record.id] as Span;
      const outcome = outcomeOf(record.id);
      const argument = encodeURIComponent(JSON.stringify([record.id, true]));
      const nesting = covering.length > 1 ? (index === 0 ? " · innermost" : index === covering.length - 1 ? " · outermost" : " · nested") : "";
      return `$(${record.operation === "preserve" ? "shield" : "target"}) **Landscape · ${record.operation === "preserve" ? "Preserved" : "Targeted"} code**${record.name ? ` — ${record.name}` : ""}${nesting}\n\n` +
        `| | |\n|---|---|\n| Selection | \`${record.id}\` |\n| Policy | ${record.policy} |\n| Lines | ${span.start_line}–${span.end_line} |\n${record.change_type ? `| Change type | ${record.change_type} |\n` : ""}| Last outcome | ${outcome} |\n\n` +
        (record.operation === "preserve" ? "Agents may not change these lines; Crane denies the tool call and records it.\n\n" : "Agents are expected to change these lines as the policy describes.\n\n") +
        `[Open in Landscape](command:foxx.revealSelection?${argument})`;
    });
    const text = new vscode.MarkdownString(`${sections.join("\n\n---\n\n")} · [Test policies](command:foxx.test) · [Graph](command:foxx.openGraph) · [Overview](command:foxx.openSidebar)`, true);
    text.isTrusted = { enabledCommands: ["foxx.revealSelection", "foxx.test", "foxx.openGraph", "foxx.openSidebar"] };
    return new vscode.Hover(text);
  }
}

/** A node of the governance tree. */
class Node extends vscode.TreeItem {
  /** Create a tree node; it is collapsible when it has children. */
  constructor(label: string, readonly children: Node[] = [], description?: string, tooltip?: string | vscode.MarkdownString, icon?: vscode.ThemeIcon, command?: vscode.Command) {
    super(label, children.length ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.None);
    this.description = description;
    this.tooltip = tooltip;
    this.iconPath = icon;
    this.command = command;
  }
}

/**
 * A theme icon colored by outcome or status.
 * @param name codicon
 * @param state outcome or status
 * @returns icon
 */
function stateIcon(name: string, state: string | undefined): vscode.ThemeIcon {
  const color = state === "PASS" || state === "active" ? "testing.iconPassed" : state === "FAIL" || state === "UNRESOLVED" ? "testing.iconFailed" : state === "proposed" ? "editorWarning.foreground" : undefined;
  return new vscode.ThemeIcon(name, color ? new vscode.ThemeColor(color) : undefined);
}

/** The Landscape Governance view: policies with their commands, zones, flows, and context packs. */
class GovernanceTree implements vscode.TreeDataProvider<Node> {
  private readonly changed = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.changed.event;

  /** Ask VS Code to rebuild the tree. */
  refresh(): void {
    this.changed.fire();
  }

  /**
   * Return a node as a tree item.
   * @param node node
   * @returns the node
   */
  getTreeItem(node: Node): vscode.TreeItem {
    return node;
  }

  /**
   * Return the children of a node, or the root sections.
   * @param node parent
   * @returns children
   */
  getChildren(node?: Node): Node[] {
    if (node) return node.children;
    const policyNodes = policies().map((policy) => {
      const children = policy.commands.map((command) => {
        const span = spans[command.id];
        const outcome = outcomeOf(command.id);
        const tooltip = new vscode.MarkdownString(`**${command.operation} \`${command.id}\`**\n\nPolicy ${policy.name} · ${span ? `${span.path} lines ${span.start_line}–${span.end_line}` : "not found in the code"}\n\nLast outcome: **${outcome}**`);
        return new Node(`${command.operation} ${command.id}`, [], span ? `${span.path}:${span.start_line}-${span.end_line} · ${outcome}` : "UNRESOLVED", tooltip, stateIcon(command.operation === "preserve" ? "shield" : "target", outcome), { command: "foxx.revealSelection", title: "Reveal", arguments: [command.id] });
      });
      const failing = policy.commands.filter((command) => ["FAIL", "UNRESOLVED"].includes(outcomeOf(command.id))).length;
      return new Node(policy.name, children, `${policy.commands.length} · ${policy.file}`, `Policy ${policy.name} in ${policy.file}`, stateIcon("law", failing ? "FAIL" : undefined));
    });
    let governed: ReturnType<typeof entities> = [];
    try {
      governed = entities(readGovernance());
    } catch (error) {
      return [new Node("Policies", policyNodes, String(policyNodes.length), undefined, new vscode.ThemeIcon("law")), new Node("governance.yaml is invalid", [], String(error), String(error), new vscode.ThemeIcon("error", new vscode.ThemeColor("testing.iconFailed")))];
    }
    const glyphs: Record<string, string> = { zone: "symbol-namespace", flow: "git-merge", context_pack: "book" };
    /** A tree section listing governed entities of one kind. */
    const section = (kind: string, label: string) => {
      const items = governed.filter((entity) => entity.kind === kind);
      return new Node(label, items.map((entity) => new Node(entity.id, [], entity.status, new vscode.MarkdownString(`**${kind.replace("_", " ")} \`${entity.id}\`** · ${entity.status}\n\n${entity.description ?? ""}`), stateIcon(glyphs[kind], entity.status), kind === "zone" || kind === "flow" ? { command: "foxx.openEntity", title: "Open source", arguments: [kind, entity.id] } : undefined)), String(items.length), undefined, new vscode.ThemeIcon(glyphs[kind]));
    };
    return [new Node("Policies", policyNodes, String(policyNodes.length), undefined, new vscode.ThemeIcon("law")), section("zone", "Zones"), section("flow", "Flows"), section("context_pack", "Context Packs")];
  }
}

const tree = new GovernanceTree();
const codeLenses = new SelectionLenses();

/**
 * Read .crane/governance.yaml ("" when missing).
 * @returns content
 */
function readGovernance(): string {
  const file = path.join(root() ?? "", ".crane", "governance.yaml");
  return fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "";
}

/**
 * Write a governance change made in the Landscape panel (the person already filled in every value),
 * validate it with Crane, and sign it with 'crane governance sign' (only admins can; an unsigned
 * edit stops agents, since Crane cannot tell it from tampering). The previous file is restored
 * when validation or signing fails; a kept change can be undone with "Landscape: Undo Last Governance
 * Change".
 * @param change edit of the current text
 * @param summary what changed, for the person
 * @returns whether it was kept, and what to tell the person
 */
async function writeGovernance(change: (text: string) => string, summary: string, step: Step = quietStep): Promise<RunResult> {
  const before = readGovernance();
  let after: string;
  try {
    after = change(before);
  } catch (error) {
    return { ok: false, message: (error as Error).message };
  }
  const file = path.join(root() ?? "", ".crane", "governance.yaml");
  const restore = async (reason: string, failure: "VALIDATION_FAILED" | "SIGN_FAILED"): Promise<RunResult> => {
    await step("revert", "Restore the previous governance.yaml", async () => {
      fs.writeFileSync(file, before, "utf8");
      await validate(true);
    });
    record("FOXX_GOVERNANCE_REVERTED", { status: "REVERTED", failure_state: failure, statement: "Governance change reverted; it did not pass." });
    const admin = /admin|owner|not allowed|signing key/i.test(reason);
    return {
      ok: false,
      message: `The change was not kept: ${reason}`,
      hint: failure === "SIGN_FAILED" ? (admin ? "Only an admin of this repository can sign governance. Ask the owner to add your key with 'crane admin add'." : "Signing failed, so governance.yaml was restored to its signed version.") : "governance.yaml was restored to its signed version.",
      actions: [{ id: "open:output", label: "Show Crane output", kind: "command" }],
    };
  };
  const relative = ".crane/governance.yaml";
  await step("write", `Write ${relative}`, async () => fs.writeFileSync(file, after, "utf8"));
  // The file is unsigned until signed below, so that one finding is expected here
  const blocking = (report: ValidateReport | undefined) => report?.findings.filter((finding) => (finding.severity === "HIGH" || finding.severity === "CRITICAL") && finding.code !== "governance_yaml_changed" && (finding.code.startsWith("governance") || finding.code.startsWith("flow") || finding.code.startsWith("selector"))) ?? [];
  const report = await step("validate", "Validate governance (crane validate)", () => validate(true), (report) => ({ ok: Boolean(report) && blocking(report).length === 0, detail: report ? blocking(report).map((finding) => finding.message).join("; ") || undefined : "validation did not run" }));
  const errors = blocking(report);
  if (!report || errors.length) return restore(errors.map((finding) => finding.message).join("; ") || "validation did not run", "VALIDATION_FAILED");
  const signed = await step("sign", "Sign with your admin key (crane governance sign)", () => crane(["governance", "sign"]), (signed) => ({ ok: Boolean(signed) && signed!.code === 0, detail: signed && signed.code !== 0 ? (signed.stderr || signed.stdout).trim().replace(/^crane: /, "") : undefined }));
  if (!signed || signed.code !== 0) return restore((signed?.stderr || signed?.stdout || "crane governance sign did not run").trim().replace(/^crane: /, ""), "SIGN_FAILED");
  lastGovernanceText = before;
  await step("refresh", "Refresh selections and decorations", () => validate(true));
  tree.refresh();
  return {
    ok: true,
    message: `${summary[0].toUpperCase()}${summary.slice(1)}.`,
    hint: "Signed and saved in .crane/governance.yaml. Commit .crane to share it with your team.",
    actions: [{ id: "undo", label: "Undo", kind: "run" }, { id: "open:governance", label: "Open governance.yaml", kind: "command" }],
  };
}

/**
 * Ask for one of a list of values.
 * @param values values
 * @param placeHolder prompt
 * @returns the value, or undefined when cancelled
 */
async function pick<T extends string>(values: readonly T[], placeHolder: string): Promise<T | undefined> {
  return ui().pick({ title: placeHolder, items: values.map((value) => ({ label: value, value })) });
}

/**
 * The Landscape dialogs every command asks through (never native pop-ups).
 * @returns dialogs
 */
function ui(): Dialogs {
  return Workbench.dialogs(extensionUri);
}

// ---------------------------------------------------------------- live agent context

/** Lines an agent is working in that have context: a tinted background and a bar on the left. */
const liveHighlight = vscode.window.createTextEditorDecorationType({
  isWholeLine: true,
  backgroundColor: "rgba(255, 122, 26, 0.10)",
  borderColor: "rgba(255, 122, 26, 0.85)",
  borderStyle: "solid",
  borderWidth: "0 0 0 3px",
  overviewRulerColor: "rgba(255, 122, 26, 0.9)",
  overviewRulerLane: vscode.OverviewRulerLane.Right,
});
/** The context itself, after the first line, on a highlighted label. */
const liveLabel = vscode.window.createTextEditorDecorationType({
  after: { margin: "0 0 0 2.5em", color: "#1a0d05", backgroundColor: "#ffb347", fontWeight: "600" },
});
/** The status bar while an agent works in code with context. */
const liveStatus = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 49);
liveStatus.command = { command: "foxx.openSidebar", title: "Show the agent context" };
let liveWatcher: fs.FSWatcher | undefined;
let liveClear: NodeJS.Timeout | undefined;

/**
 * Ask Crane where it publishes the live agent context ('crane foxx live --json'), show the current
 * one, and watch the file for the next. Older Crane releases have no live context: nothing starts.
 */
async function watchLive(): Promise<void> {
  const directory = root();
  if (!directory || liveWatcher) return;
  const result = await runCrane(executable(), directory, ["foxx", "live", "--json"]);
  const answer = result.code === 0 ? parseJson<{ path: string; live: LiveContext | null }>(result) : undefined;
  if (!answer?.path) return;
  const file = answer.path;
  if (answer.live) showLive(answer.live);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  let pending: NodeJS.Timeout | undefined;
  liveWatcher = fs.watch(path.dirname(file), (_event, name) => {
    if (name && String(name) !== path.basename(file)) return;
    clearTimeout(pending);
    pending = setTimeout(() => {
      try {
        showLive(JSON.parse(fs.readFileSync(file, "utf8")) as LiveContext);
      } catch {
        // The file is replaced atomically; a read between writes is retried on the next change
      }
    }, 120);
  });
}

/**
 * Show an agent context: highlight it in the editor, the sidebar, and the status bar, and clear it
 * when the agent moves on (no new context for a while).
 * @param live the context Crane published
 */
function showLive(live: LiveContext): void {
  if (!vscode.workspace.getConfiguration("foxx").get<boolean>("agentContext", true) || !liveFresh(live, Date.now())) return;
  liveContext = live;
  const where = live.contexts.map((context) => `${context.kind} ${context.name ?? context.id}`).join(", ");
  liveStatus.text = `$(sparkle) ${live.agent || "Agent"} · ${where}`;
  const tooltip = new vscode.MarkdownString(`**Crane context while ${live.agent || "the agent"} runs ${live.tool}**\n\n${live.contexts.map((context) => `**${context.kind} ${context.name ?? context.id}**\n\n${context.text.split(/\r?\n/).map((line) => `> ${line}`).join("\n")}`).join("\n\n")}`);
  liveStatus.tooltip = tooltip;
  liveStatus.show();
  decorateLive();
  FoxxSidebar.update();
  clearTimeout(liveClear);
  liveClear = setTimeout(() => {
    liveContext = undefined;
    liveStatus.hide();
    decorateLive();
    FoxxSidebar.update();
  }, 45_000);
}

/** Highlight the live context in every visible editor showing a file it applies to. */
function decorateLive(): void {
  for (const editor of vscode.window.visibleTextEditors) {
    const file = relative(editor.document.uri.fsPath);
    const lines: vscode.DecorationOptions[] = [];
    const labels: vscode.DecorationOptions[] = [];
    for (const context of liveContext?.contexts ?? []) {
      for (const location of context.locations.filter((item) => item.path === file)) {
        const start = Math.max(0, (location.start_line ?? 1) - 1);
        const end = Math.min(editor.document.lineCount - 1, Math.max(start, (location.end_line ?? location.start_line ?? 1) - 1));
        const hover = new vscode.MarkdownString(`**Crane context · ${context.kind} ${context.name ?? context.id}**\n\n${context.text.split(/\r?\n/).map((line) => `> ${line}`).join("\n")}\n\n_${liveContext?.agent || "The agent"} · ${liveContext?.tool}_`);
        lines.push({ range: new vscode.Range(start, 0, end, 0), hoverMessage: hover });
        labels.push({ range: new vscode.Range(start, Number.MAX_SAFE_INTEGER, start, Number.MAX_SAFE_INTEGER), hoverMessage: hover, renderOptions: { after: { contentText: ` ${contextLabel(context, liveContext?.agent)} ` } } });
      }
    }
    editor.setDecorations(liveHighlight, lines);
    editor.setDecorations(liveLabel, labels);
  }
}

/**
 * Open the code a live context applies to.
 * @param file repository-relative path
 * @param line 1-based line
 */
async function revealContext(file: string, line: number): Promise<void> {
  const directory = root();
  if (!directory) return;
  const absolute = path.resolve(directory, file);
  const inside = path.relative(directory, absolute);
  if (inside.startsWith("..") || path.isAbsolute(inside) || !fs.existsSync(absolute)) return;
  const at = Math.max(0, (Number.isFinite(line) ? line : 1) - 1);
  await vscode.window.showTextDocument(vscode.Uri.file(absolute), { preview: false, viewColumn: vscode.ViewColumn.One, selection: new vscode.Range(at, 0, at, 0) });
}

/**
 * The Zones and Flows of .crane/governance.yaml.
 * @returns targets, none when the file cannot be read
 */
function targetsOf(): { kind: "zone" | "flow"; id: string; status: string }[] {
  try {
    return entities(readGovernance())
      .filter((entity) => entity.kind === "zone" || entity.kind === "flow")
      .map((entity) => ({ kind: entity.kind as "zone" | "flow", id: entity.id, status: entity.status }));
  } catch {
    return [];
  }
}

/**
 * Register the commands, views, and listeners.
 * @param context extension context
 */
export function activate(context: vscode.ExtensionContext): void {
  context.subscriptions.push(vscode.commands.registerCommand("foxx.downloadDesktop", () =>
    vscode.env.openExternal(vscode.Uri.parse("https://github.com/Landscape-Of-Agents/Landscape/releases/latest"))
  ));
  output = vscode.window.createOutputChannel("Landscape");
  diagnostics = vscode.languages.createDiagnosticCollection("crane");
  /** Register a command and dispose it with the extension. */
  const register = (command: string, callback: (...args: unknown[]) => unknown) => context.subscriptions.push(vscode.commands.registerCommand(command, callback));
  // The title button passes the editor's file, so only the Explorer entry opens a whole file
  extensionVersion = String(context.extension.packageJSON.version ?? "");
  // The title button passes the editor's file, the status bar passes STATUS_BAR, a keybinding nothing
  register("foxx.menu", (arg) => openPanel(undefined, arg instanceof vscode.Uri ? "TITLE_BUTTON" : arg === "STATUS_BAR" || arg === "SIDEBAR" ? arg : "KEYBINDING"));
  register("foxx.openFile", (uri) => openPanel(uri instanceof vscode.Uri ? uri : undefined, "EXPLORER"));
  register("foxx.setup", () => setUp());
  register("foxx.createPolicy", () => createPolicy());
  register("foxx.connectZonesFlow", () => connectZonesFlow());
  register("foxx.openEntity", (kind, id) => {
    // The sidebar passes one "kind:id" argument; the governance tree passes two
    if (typeof kind === "string" && id === undefined && kind.includes(":")) [kind, id] = kind.split(/:(.*)/s);
    if ((kind === "zone" || kind === "flow") && typeof id === "string") return openGovernanceEntity(kind, id);
    return undefined;
  });
  register("foxx.flowReading", flowReading);
  register("foxx.agentReviews", reviewAgentActions);
  register("foxx.openGraph", (mode) => FoxxGraph.show(extensionUri, graphHost, mode === "connect"));
  register("foxx.createCheckpoint", () => createCheckpoint());
  register("foxx.moveToPolicy", () => moveToPolicy());
  register("foxx.installHooks", () => installHooks());
  register("foxx.validate", () => validate());
  register("foxx.test", () => test());
  register("foxx.refresh", async () => {
    await validate(true);
    await bricks?.load();
  });
  register("foxx.revealSelection", (id, open) => revealSelection(String(id), open === true));
  register("foxx.openSidebar", () => vscode.commands.executeCommand("foxx.sidebar.focus"));
  register("foxx.policyStatus", async () => {
    const policy = await pick(policies().map((policy) => policy.name), "Policy");
    if (!policy) return;
    await crane(["policy", policy, "status"]);
    output.show(true);
  });
  register("foxx.undoGovernanceChange", async () => {
    const result = await runAction("undo", {}, undefined);
    (result.ok ? vscode.window.showInformationMessage : vscode.window.showErrorMessage)(`Landscape: ${result.message}`);
  });
  context.subscriptions.push(
    output,
    diagnostics,
    vscode.window.registerTreeDataProvider("foxx.governance", tree),
    vscode.window.registerWebviewViewProvider(FoxxSidebar.id, new FoxxSidebar(context.extensionUri, sidebarHost)),
    vscode.languages.registerCodeLensProvider({ scheme: "file" }, codeLenses),
    vscode.languages.registerHoverProvider({ scheme: "file" }, new SelectionHovers()),
    vscode.window.onDidChangeVisibleTextEditors(() => decorateAll()),
    vscode.workspace.onDidSaveTextDocument(async (document) => {
      if (!vscode.workspace.getConfiguration("foxx").get<boolean>("validateOnSave", true)) return;
      const report = await validate(true);
      if (!report) return;
      const failing = Object.values(report.selections).filter((span) => span === null).length;
      const serious = report.findings.some((finding) => finding.severity === "HIGH" || finding.severity === "CRITICAL");
      record("FOXX_VALIDATED_ON_SAVE", {
        status: report.findings.length ? "FINDINGS" : "PASS",
        statement: report.findings.length ? "Validation on save found problems." : "Validation on save passed.",
        assessment: failing ? "UNRESOLVED" : serious ? "VIOLATION" : "COMPLIANT",
        diagnostics: report.findings.length,
        selections_failing: failing,
        saved_file: document.uri.scheme === "file" ? relative(document.uri.fsPath) : undefined,
      });
    }),
  );
  extensionUri = context.extensionUri;
  extensionContext = context;
  // Bricks and the command families (controls): every action runs the Crane CLI
  bricks = new Bricks({
    crane: (args) => crane(args),
    root,
    targets: targetsOf,
    record,
    refresh: async () => {
      await validate(true);
    },
    output,
    ui,
  });
  bricks.register(context);
  void bricks.load();
  // Semantic anchors: Attach meaning, labels and hovers on anchored code, reviews
  new Anchors({ crane: (args) => crane(args), root, output, record }).register(context);
  // The governed agent network: the current agent's inbox, inspection requests, reviewer actions
  new Network({
    crane: (args) => crane(args),
    git: (args) =>
      new Promise((resolve) => {
        const directory = root();
        if (!directory) return resolve(undefined);
        execFile("git", args, { cwd: directory, windowsHide: true, maxBuffer: 16 * 1024 * 1024 }, (error, stdout) => resolve(error ? undefined : String(stdout)));
      }),
    root,
    output,
    record,
  }).register(context);
  // The Bricks and Resident Agents panels: a graph of the Zones and Flows with what hangs on them
  const panelDeps: PanelDeps = {
    crane: (args, input) => crane(args, input),
    graph: (refresh) => graphHost.load(refresh),
    targets: targetsOf,
    refresh: async () => {
      await Promise.all([bricks?.load(), agents.load()]);
      await validate(true);
    },
    record,
  };
  const agents = new AgentsTree(panelDeps);
  const brickPanel = bricksHost(panelDeps);
  const agentPanel = agentsHost(panelDeps, () => void agents.load());
  register("foxx.bricks.openPanel", (target) => Workbench.show(extensionUri, BRICKS_PAGE, brickPanel, typeof target === "string" ? target : undefined));
  register("foxx.agents.openPanel", (target) => Workbench.show(extensionUri, AGENTS_PAGE, agentPanel, typeof target === "string" ? target : undefined));
  register("foxx.agents.refresh", () => agents.load());
  // The Agent Network panel: build the draft as a graph and watch runs live. Signing (approve) and
  // delivery controls need the admin key, so they run in a terminal the person sees.
  let networkTerminal: vscode.Terminal | undefined;
  const networkPanel = networkHost(panelDeps, (line) => {
    if (!networkTerminal || networkTerminal.exitStatus) networkTerminal = vscode.window.createTerminal({ name: "Landscape · Crane admin", cwd: root() });
    const program = executable();
    networkTerminal.show();
    // Typed, not run: the person reads it and presses Enter
    const quoted = /\s/.test(program) ? (process.platform === "win32" ? `& "${program}"` : `"${program}"`) : program;
    networkTerminal.sendText(`${quoted} ${line}`, false);
  });
  register("foxx.network.openPanel", () => Workbench.show(extensionUri, NETWORK_PAGE, networkPanel));
  // Flow contracts: the last result underlined in the editor, recomputed after a save in scope, and
  // the panel to author, try, and publish a contract. Approving signs with the admin key, so it is
  // typed into the admin terminal; running the tests runs in a terminal the person sees.
  let contractsTerminal: vscode.Terminal | undefined;
  const contractsTerminalLine = (line: string, run: boolean) => {
    const admin = !run;
    let terminal = admin ? networkTerminal : contractsTerminal;
    if (!terminal || terminal.exitStatus) {
      terminal = vscode.window.createTerminal({ name: admin ? "Landscape · Crane admin" : "Landscape · Flow contracts", cwd: root() });
      if (admin) networkTerminal = terminal;
      else contractsTerminal = terminal;
    }
    const program = executable();
    terminal.show();
    const quoted = /\s/.test(program) ? (process.platform === "win32" ? `& "${program}"` : `"${program}"`) : program;
    terminal.sendText(`${quoted} ${line}`, run);
  };
  const contractEditor = new ContractEditor({
    crane: (args) => (root() ? crane(args) : Promise.resolve(undefined)),
    root,
    terminal: contractsTerminalLine,
    markdown: showMarkdown,
    record,
  });
  contractEditor.register(context);
  context.subscriptions.push(contractEditor.onDidChange(() => Workbench.update(CONTRACTS_PANEL)));
  const contractsPanel = contractsHost({
    ...panelDeps,
    terminal: contractsTerminalLine,
    open: (file, line) => contractEditor.open(file, line),
    diagnostics: () => contractEditor.refresh(),
  });
  register("foxx.contracts.openPanel", () => Workbench.show(extensionUri, CONTRACTS_PAGE, contractsPanel));
  // Session protection: a compact status item (mode · agent · task · time left) for repositories
  // that enabled it, which opens the Session protection panel. Newly blocked actions are announced
  // once per rule and tool, so repeats do not stack up. Older Crane releases have no 'crane session
  // status': the item stays hidden.
  const protectionItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 48);
  protectionItem.command = { command: "foxx.protection.openPanel", title: "Open Session protection" };
  let protectionStatus: ProtectionStatus | undefined;
  let shownNotices: Notice[] | undefined;
  const drawProtection = () => {
    const item = statusItem(protectionStatus, Math.floor(Date.now() / 1000));
    if (!item.visible) {
      protectionItem.hide();
      return;
    }
    protectionItem.text = item.text;
    protectionItem.tooltip = item.tooltip;
    protectionItem.accessibilityInformation = { label: item.tooltip.split("\n")[0], role: "button" };
    protectionItem.backgroundColor = item.tone === "error" ? new vscode.ThemeColor("statusBarItem.errorBackground") : item.tone === "warning" ? new vscode.ThemeColor("statusBarItem.warningBackground") : undefined;
    protectionItem.show();
  };
  const readProtection = async () => {
    if (!root() || craneKnown?.state !== "ok") {
      protectionStatus = undefined;
      drawProtection();
      return;
    }
    const result = await crane(["session", "status", "--format", "json"]);
    let data: ProtectionStatus | undefined;
    try {
      const envelope = result && result.code === 0 ? (JSON.parse(result.stdout) as { data?: ProtectionStatus }) : undefined;
      data = envelope?.data && typeof envelope.data.enabled === "boolean" ? envelope.data : undefined;
    } catch {
      data = undefined;
    }
    protectionStatus = data;
    const notices = data?.notices ?? [];
    if (shownNotices) {
      for (const line of newNotices(shownNotices, notices).slice(0, 3)) {
        void vscode.window.showWarningMessage(line, "Open Session protection").then((choice) => {
          if (choice) void vscode.commands.executeCommand("foxx.protection.openPanel");
        });
      }
    }
    shownNotices = notices;
    drawProtection();
  };
  const protectionPanel = protectionHost({
    ...panelDeps,
    terminal: contractsTerminalLine,
    changed: () => void readProtection(),
  });
  register("foxx.protection.openPanel", () => Workbench.show(extensionUri, PROTECTION_PAGE, protectionPanel));
  register("foxx.protection.refresh", async () => {
    await readProtection();
    Workbench.update(PROTECTION_PANEL);
  });
  // The time left changes every minute; the status is read again every 20 seconds
  const protectionTimer = setInterval(() => void readProtection(), 20_000);
  const protectionClock = setInterval(drawProtection, 60_000);
  context.subscriptions.push(protectionItem, { dispose: () => { clearInterval(protectionTimer); clearInterval(protectionClock); } });
  setTimeout(() => void readProtection(), 1500);
  // Change impact: Landscape → Preview impact on the symbol at the cursor (hypothetical), on your
  // changes (the open buffer when it is unsaved, else the working tree), or on the staged diff. The
  // panel opens beside the editor without taking the keyboard; a save or an edit of the analyzed
  // file asks again, and the newer request stops the older one. Works without 'crane init'.
  const impactFolder = (uri?: vscode.Uri): string | undefined => (uri ? vscode.workspace.getWorkspaceFolder(uri)?.uri.fsPath : undefined) ?? root() ?? gitFolder();
  const impactSession = new ImpactSession({
    crane: async (folder, args, signal) => {
      const checked = await checkCrane();
      if (checked.state !== "ok") {
        void warnCrane(checked);
        return undefined;
      }
      const result = await runCrane(executable(), folder, args, "", signal);
      if (result.code !== 0 && result.code !== 130) output.appendLine(`$ crane ${args.join(" ")}\n${(result.stderr || result.stdout).trim()}`);
      return result;
    },
    buffer: (file) => vscode.workspace.textDocuments.find((document) => document.uri.fsPath === file && document.isDirty)?.getText(),
    scratch,
    open: async (folder, location) => {
      const document = await vscode.workspace.openTextDocument(path.join(folder, location.path));
      const line = Math.max(0, Math.min(location.start_line - 1, document.lineCount - 1));
      const column = vscode.window.visibleTextEditors.find((editor) => editor.document.uri.scheme === "file")?.viewColumn ?? vscode.ViewColumn.One;
      await vscode.window.showTextDocument(document, { viewColumn: column, selection: new vscode.Range(line, 0, line, 0), preview: true });
      if (location.side === "base") void vscode.window.setStatusBarMessage("Landscape: this place is from the base revision; the line may have moved since.", 5000);
    },
    diff: async (folder, file) => {
      const uri = vscode.Uri.file(path.join(folder, file));
      await vscode.commands.executeCommand("git.openChange", uri).then(undefined, () => vscode.window.showTextDocument(uri, { preview: true }));
    },
    pick: (items) => Workbench.dialogs(extensionUri).pick({ title: "Open affected code", items: items.map((item) => ({ label: item.label, description: `${item.location.path}:${item.location.start_line}`, detail: item.detail, value: item.location })), button: "Open" }),
    copy: (text) => Promise.resolve(vscode.env.clipboard.writeText(text)),
    terminal: (line) => contractsTerminalLine(line, true),
    confirm: (title, detail, button) => Workbench.dialogs(extensionUri).confirm(title, detail, button),
    changed: () => Workbench.update(IMPACT_PANEL),
  });
  const impactPanel = impactHost(impactSession);
  const previewImpact = (request: ImpactRequest) => {
    Workbench.show(extensionUri, IMPACT_PAGE, impactPanel, undefined, true);
    void impactSession.analyze(request);
  };
  register("foxx.impact.openPanel", () => Workbench.show(extensionUri, IMPACT_PAGE, impactPanel, undefined, true));
  register("foxx.impact.refresh", () => void impactSession.analyze());
  register("foxx.impact.previewSymbol", () => {
    const editor = vscode.window.activeTextEditor;
    const folder = impactFolder(editor?.document.uri);
    if (!editor || !folder) return void vscode.window.showWarningMessage("Landscape: open a file of a Git repository first.");
    previewImpact({ folder, target: { kind: "symbol", file: editor.document.uri.fsPath, line: editor.selection.active.line + 1 } });
  });
  register("foxx.impact.previewChanges", (resource?: unknown) => {
    const uri = resource instanceof vscode.Uri ? resource : (resource as { resourceUri?: vscode.Uri } | undefined)?.resourceUri ?? vscode.window.activeTextEditor?.document.uri;
    const folder = impactFolder(uri);
    if (!folder) return void vscode.window.showWarningMessage("Landscape: open a Git repository first.");
    previewImpact({ folder, target: { kind: "changes", file: uri?.scheme === "file" ? uri.fsPath : undefined } });
  });
  register("foxx.impact.previewStaged", (resource?: unknown) => {
    const uri = (resource as { resourceUri?: vscode.Uri; rootUri?: vscode.Uri } | undefined)?.rootUri ?? (resource as { resourceUri?: vscode.Uri } | undefined)?.resourceUri ?? vscode.window.activeTextEditor?.document.uri;
    const folder = impactFolder(uri);
    if (!folder) return void vscode.window.showWarningMessage("Landscape: open a Git repository first.");
    previewImpact({ folder, target: { kind: "staged" } });
  });
  let impactTimer: NodeJS.Timeout | undefined;
  const impactAgain = (document: vscode.TextDocument, delay: number) => {
    const current = impactSession.current;
    if (!current || !Workbench.isOpen(IMPACT_PANEL) || document.uri.scheme !== "file") return;
    const watched = current.target.kind === "changes" && (!current.target.file || current.target.file === document.uri.fsPath);
    if (!watched) return;
    if (impactTimer) clearTimeout(impactTimer);
    impactTimer = setTimeout(() => void impactSession.analyze(), delay);
  };
  context.subscriptions.push(
    vscode.workspace.onDidSaveTextDocument((document) => impactAgain(document, 400)),
    vscode.workspace.onDidChangeTextDocument((event) => event.contentChanges.length && impactAgain(event.document, 1500)),
    { dispose: () => impactTimer && clearTimeout(impactTimer) },
  );
  context.subscriptions.push(vscode.window.registerWebviewViewProvider(BricksLauncher.id, new BricksLauncher()));
  const agentsView = vscode.window.createTreeView("foxx.agents", { treeDataProvider: agents });
  // Showing the Agents view opens the Resident Agents panel beside the editor
  context.subscriptions.push(agentsView, agentsView.onDidChangeVisibility((event) => {
    if (event.visible) void vscode.commands.executeCommand("foxx.agents.openPanel");
  }));
  // Opening the view can be what started the extension: no change of visibility follows then
  if (agentsView.visible) setTimeout(() => void vscode.commands.executeCommand("foxx.agents.openPanel"), 0);
  if (root()) void agents.load();
  // The sidebar passes one "path#Lline" argument
  register("foxx.revealContext", (target) => {
    const [file, line] = String(target).split("#L");
    return revealContext(file, Number(line));
  });
  context.subscriptions.push(liveStatus, liveHighlight, liveLabel, vscode.window.onDidChangeVisibleTextEditors(() => decorateLive()), { dispose: () => liveWatcher?.close() });
  context.subscriptions.push(
    vscode.window.onDidChangeTextEditorSelection(async (event) => {
      if (event.textEditor.document.uri.scheme !== "file") return;
      lastSelection = await describeSelection(event.textEditor);
      FoxxPanel.select(lastSelection);
    }),
  );
  // Agents keep working while the views are open: refresh their activity every 30 seconds then
  const activityTimer = setInterval(() => {
    if ((FoxxSidebar.visible || FoxxGraph.open) && root() && craneKnown?.state === "ok") void refreshGraph();
  }, 30_000);
  context.subscriptions.push({ dispose: () => clearInterval(activityTimer) });
  status = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 50);
  status.command = { command: "foxx.menu", title: "Landscape", arguments: ["STATUS_BAR"] };
  context.subscriptions.push(status);
  updateStatus();
  void vscode.commands.executeCommand("setContext", "foxx.ready", Boolean(root()));
  void checkCrane().then((checked) => {
    updateStatus();
    if (checked.state !== "ok") void warnCrane(checked);
    else if (root()) {
      void validate(true);
      void watchLive();
    }
  });
  context.subscriptions.push(
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (!event.affectsConfiguration("foxx.cranePath")) return;
      craneChecked = undefined;
      craneKnown = undefined;
      craneWarned = false;
      void checkCrane().then((checked) => {
        updateStatus();
        if (checked.state !== "ok") void warnCrane(checked);
        else if (root()) void validate(true);
      });
    }),
  );
}

/** Nothing to clean up beyond the disposables. */
export function deactivate(): void {}
