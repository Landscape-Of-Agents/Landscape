// Semantic anchors in VS Code: "Landscape → Attach meaning" on a selection (context menu, command
// palette, and the Landscape panel), a breadcrumb to choose the entity with its exact lines shown
// before saving, one required question, and a draft whose diff and policy consequence are shown
// before it is saved. Anchored code gets a label and a hover (summary, scope, review, access, and
// links to the evidence, where it is used, and the agent context a session would receive). Reviews
// show the reviewed and the current definitions side by side.
// Everything runs through the Crane CLI ('crane anchor', 'crane context'); source files are never
// written, and nothing here can approve for an agent (Crane refuses reviews from agents).

import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as vscode from "vscode";

import { CraneResult } from "./core/crane";
import {
  accessLabel,
  addArgs,
  contextArgs,
  Crumb,
  crumbChoices,
  Decision,
  decisionsFor,
  decorationLabel,
  Envelope,
  hoverMarkdown,
  Lookup,
  MeaningInput,
  MODES,
  parseEnvelope,
  QUEUE_FILTERS,
  QueueRow,
  reviewArgs,
  reviewLabel,
} from "./core/anchors";

/** What the anchors module needs from the extension. */
export interface AnchorDeps {
  /** Run Crane in the repository (undefined when there is none). */
  crane(args: string[]): Promise<CraneResult | undefined>;
  /** The repository root. */
  root(): string | undefined;
  /** The Landscape output channel. */
  output: vscode.OutputChannel;
  /** Record an editor event (best effort). */
  record(name: string, fields: Record<string, string | number | boolean | undefined>): void;
}

/** The data of 'crane anchor add --format json'. */
interface AddData {
  anchor_id: string;
  saved: boolean;
  breadcrumb: Crumb[];
  agentscript: string;
  diff: { meaning: { from: string | null; to: string } | string | null; binding: string[] | { field: string; from: unknown; to: unknown }[]; policy: { mode: string; consequence: string } };
  draft: { intent: { title: string }; preview: boolean };
  evidence_digest: string;
  tests: { name: string; found: boolean }[];
  preview: boolean;
}

/** The data of 'crane anchor diff --format json'. */
interface DiffData {
  anchor_id: string;
  evidence_digest: string;
  side_by_side: { old: { qualified: string; signature: string; path: string; source: string | null } | null; candidate: { qualified: string; signature: string; path: string; start_line: number; source: string | null } | null };
}

/** The scheme of the read-only documents shown for reviews and agent context previews. */
const SCHEME = "landscape-anchor";

/** The semantic anchors of the open repository in the editor. */
export class Anchors implements vscode.HoverProvider, vscode.TextDocumentContentProvider {
  private rows: QueueRow[] = [];
  private loading: Promise<void> | undefined;
  private readonly documents = new Map<string, string>();
  private readonly changed = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.changed.event;
  private readonly label = vscode.window.createTextEditorDecorationType({
    after: { margin: "0 0 0 2em", color: new vscode.ThemeColor("editorCodeLens.foreground"), fontStyle: "italic" },
    overviewRulerColor: new vscode.ThemeColor("charts.blue"),
    overviewRulerLane: vscode.OverviewRulerLane.Center,
  });
  private readonly attention = vscode.window.createTextEditorDecorationType({
    after: { margin: "0 0 0 2em", color: new vscode.ThemeColor("editorWarning.foreground"), fontStyle: "italic" },
    overviewRulerColor: new vscode.ThemeColor("editorWarning.foreground"),
    overviewRulerLane: vscode.OverviewRulerLane.Center,
  });
  private readonly scope = vscode.window.createTextEditorDecorationType({
    backgroundColor: new vscode.ThemeColor("editor.rangeHighlightBackground"),
    isWholeLine: true,
    border: "1px dashed",
    borderColor: new vscode.ThemeColor("focusBorder"),
  });

  /**
   * @param deps what the extension provides
   */
  constructor(private readonly deps: AnchorDeps) {}

  /**
   * Register the commands, hover, decorations, and read-only documents.
   * @param context extension context
   */
  register(context: vscode.ExtensionContext): void {
    const register = (command: string, callback: (...args: unknown[]) => unknown) => context.subscriptions.push(vscode.commands.registerCommand(command, callback));
    register("foxx.attachMeaning", () => this.attach());
    register("foxx.anchors.review", (id) => this.review(typeof id === "string" ? id : undefined));
    register("foxx.anchors.queue", () => this.queue());
    register("foxx.anchors.refresh", () => this.load());
    register("foxx.anchors.showEvidence", (file, line) => this.evidence(...this.place(file, line)));
    register("foxx.anchors.whereUsed", (file, line) => this.whereUsed(...this.place(file, line)));
    register("foxx.anchors.previewContext", (file, line) => this.previewContext(...this.place(file, line)));
    context.subscriptions.push(
      this.label,
      this.attention,
      this.scope,
      this.changed,
      vscode.languages.registerHoverProvider({ scheme: "file" }, this),
      vscode.workspace.registerTextDocumentContentProvider(SCHEME, this),
      vscode.window.onDidChangeVisibleTextEditors(() => this.decorate()),
      vscode.workspace.onDidSaveTextDocument(() => void this.load()),
    );
    if (this.deps.root()) void this.load();
  }

  /**
   * The read-only text of a review or preview document.
   * @param uri document address
   * @returns text
   */
  provideTextDocumentContent(uri: vscode.Uri): string {
    return this.documents.get(uri.toString()) ?? "";
  }

  /**
   * Show a read-only document.
   * @param name file name (its extension picks the language)
   * @param text content
   * @returns address
   */
  private show(name: string, text: string): vscode.Uri {
    const uri = vscode.Uri.from({ scheme: SCHEME, path: `/${name}`, query: String(Date.now()) });
    this.documents.set(uri.toString(), text);
    this.changed.fire(uri);
    return uri;
  }

  /**
   * Run a Crane command that prints a JSON envelope.
   * @param args arguments (ending with --format json)
   * @returns envelope and exit code, or an error message
   */
  private async json<T>(args: string[]): Promise<{ envelope?: Envelope<T>; code: number; error?: string }> {
    const result = await this.deps.crane(args);
    if (!result) return { code: 1, error: "Crane is not set up in this folder." };
    const envelope = parseEnvelope<T>(result.stdout);
    const error = envelope ? undefined : (result.stderr || result.stdout).trim().replace(/^crane: /, "") || `crane exited with ${result.code}`;
    return { envelope, code: result.code, error };
  }

  /**
   * Load the anchors of the repository and decorate the visible editors.
   */
  async load(): Promise<void> {
    if (this.loading) return this.loading;
    this.loading = (async () => {
      const answer = await this.json<{ rows: QueueRow[] }>(["anchor", "list", "--format", "json"]);
      this.rows = answer.envelope?.data?.rows ?? [];
      this.decorate();
    })().finally(() => (this.loading = undefined));
    return this.loading;
  }

  /**
   * The repository-relative path of a document.
   * @param uri document
   * @returns path with forward slashes, or undefined outside the repository
   */
  private relative(uri: vscode.Uri): string | undefined {
    const root = this.deps.root();
    if (!root || uri.scheme !== "file") return undefined;
    const relative = path.relative(root, uri.fsPath);
    return relative.startsWith("..") || path.isAbsolute(relative) ? undefined : relative.split(path.sep).join("/");
  }

  /**
   * Label the first line of each anchored entity in the visible editors, with its status in words.
   */
  decorate(): void {
    for (const editor of vscode.window.visibleTextEditors) {
      const file = this.relative(editor.document.uri);
      const normal: vscode.DecorationOptions[] = [];
      const warn: vscode.DecorationOptions[] = [];
      for (const row of this.rows) {
        const now = row.now;
        if (!file || !now || now.path !== file || now.line < 1 || now.line > editor.document.lineCount) continue;
        const line = editor.document.lineAt(now.line - 1);
        const option = { range: new vscode.Range(line.range.end, line.range.end), renderOptions: { after: { contentText: decorationLabel(row) } } };
        (row.status === "current" ? normal : warn).push(option);
      }
      editor.setDecorations(this.label, normal);
      editor.setDecorations(this.attention, warn);
    }
  }

  /**
   * The hover of anchored code: the lookup Crane answers for that line, now.
   * @param document document
   * @param position position
   * @returns hover, or undefined outside anchored code
   */
  async provideHover(document: vscode.TextDocument, position: vscode.Position): Promise<vscode.Hover | undefined> {
    const file = this.relative(document.uri);
    const line = position.line + 1;
    const row = this.rows.find((item) => item.now && item.now.path === file && item.now.line <= line && (item.now.end_line ?? item.now.line) >= line);
    if (!file || !row) return undefined;
    const buffer = document.isDirty ? this.buffer(document) : undefined;
    const answer = await this.json<Lookup>(contextArgs(file, line, { buffer }));
    const lookup = answer.envelope?.data;
    if (!lookup) return undefined;
    const argument = encodeURIComponent(JSON.stringify([file, line]));
    const markdown = new vscode.MarkdownString(
      hoverMarkdown(lookup, {
        evidence: `command:foxx.anchors.showEvidence?${argument}`,
        uses: `command:foxx.anchors.whereUsed?${argument}`,
        preview: `command:foxx.anchors.previewContext?${argument}`,
      }),
    );
    markdown.isTrusted = { enabledCommands: ["foxx.anchors.showEvidence", "foxx.anchors.whereUsed", "foxx.anchors.previewContext"] };
    return new vscode.Hover(markdown);
  }

  /**
   * Write an unsaved document to a temporary file Crane reads as a preview (never signed).
   * @param document document
   * @returns file path
   */
  private buffer(document: vscode.TextDocument): string {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-buffer-"));
    const file = path.join(directory, path.basename(document.uri.fsPath));
    fs.writeFileSync(file, document.getText(), "utf8");
    return file;
  }

  /**
   * The place a command acts on: given by a hover link, else the active editor's cursor.
   * @param file repository-relative path, when given
   * @param line line, when given
   * @returns [file, line]
   */
  private place(file: unknown, line: unknown): [string | undefined, number | undefined] {
    if (typeof file === "string" && typeof line === "number") return [file, line];
    const editor = vscode.window.activeTextEditor;
    if (!editor) return [undefined, undefined];
    return [this.relative(editor.document.uri), editor.selection.active.line + 1];
  }

  /**
   * Attach meaning to the selected code: choose the entity, answer one question, see the draft and
   * what it changes, then save it as a draft for review.
   * @returns the saved anchor id, or undefined
   */
  async attach(): Promise<string | undefined> {
    const editor = vscode.window.activeTextEditor;
    const file = editor && this.relative(editor.document.uri);
    if (!editor || !file) {
      void vscode.window.showErrorMessage("Landscape: open a file of this repository and select the code to explain first.");
      return undefined;
    }
    const startLine = editor.selection.start.line + 1;
    const endLine = editor.selection.isEmpty ? undefined : editor.selection.end.line + (editor.selection.end.character === 0 && editor.selection.end.line > editor.selection.start.line ? 0 : 1);
    const buffer = editor.document.isDirty ? this.buffer(editor.document) : undefined;
    const base: MeaningInput = { file, startLine, endLine, meaning: "(draft)", buffer, dryRun: true };
    const probe = await this.json<AddData>(addArgs(base));
    const crumbs = probe.envelope?.data?.breadcrumb;
    if (!crumbs || !crumbs.length) {
      void vscode.window.showErrorMessage(`Landscape: ${probe.error ?? probe.envelope?.summary ?? "no code entity was found there"}`);
      return undefined;
    }
    try {
      // 1. The entity, smallest first, with its exact lines highlighted while choosing
      const scope = await this.chooseScope(editor, crumbs);
      if (scope === undefined) return undefined;
      const crumb = crumbs[scope];
      // 2. The one required question, and a title (inferred)
      const meaning = await vscode.window.showInputBox({
        title: `Attach meaning · ${crumb.kind} ${crumb.qualified} (lines ${crumb.start_line}–${crumb.end_line})`,
        prompt: "What should someone changing this know?",
        placeHolder: "e.g. Use createdAt for the SLA clock. Updating a ticket must never restart it.",
        ignoreFocusOut: true,
        validateInput: (value) => (value.trim() ? undefined : "Answer the question; it is what agents and people will read."),
      });
      if (!meaning) return undefined;
      const inferred = scope === 0 ? probe.envelope?.data?.draft.intent.title : undefined;
      const title = await vscode.window.showInputBox({ title: "Title", prompt: "A short name for this meaning", value: inferred ?? crumb.qualified.split(".").pop() ?? "", ignoreFocusOut: true });
      if (title === undefined) return undefined;
      // 3. Guidance by default; Protect and Target keep the existing rule semantics
      const mode = await vscode.window.showQuickPick(
        MODES.map((item) => ({ label: item.label, detail: item.detail, mode: item.mode })),
        { title: "What should it do?", placeHolder: "Guidance only, unless the code must stay or must change" },
      );
      if (!mode) return undefined;
      const input: MeaningInput = { ...base, scope, meaning: meaning.trim(), title: title.trim() || undefined, mode: mode.mode };
      // 4. More details, prefilled only with what the analyzer can cite
      const next = await vscode.window.showQuickPick(["Review the draft", "More details (owner, tests, Flow, Zone)"], { title: "Attach meaning", placeHolder: "Continue" });
      if (!next) return undefined;
      if (next.startsWith("More")) {
        if (!(await this.details(input, file, crumb))) return undefined;
      }
      // 5. The draft, its diff, and what it changes for policy; then save
      const preview = await this.json<AddData>(addArgs(input));
      const data = preview.envelope?.data;
      if (!data) {
        void vscode.window.showErrorMessage(`Landscape: ${preview.error ?? preview.envelope?.summary}`);
        return undefined;
      }
      const missing = data.tests.filter((test) => !test.found).map((test) => test.name);
      const detail = [
        `Scope: ${crumb.kind} ${crumb.qualified}, ${crumb.path} lines ${crumb.start_line}–${crumb.end_line}`,
        "",
        data.agentscript,
        "",
        `Policy: ${data.diff.policy.consequence}`,
        missing.length ? `Not found (kept as unresolved): ${missing.join(", ")}` : "",
        data.preview ? "Made from unsaved changes: a preview that cannot be approved until the file is saved and drafted again." : "",
        "The source file is not changed.",
      ].filter((line, index, all) => line !== "" || (index > 0 && all[index - 1] !== "")).join("\n");
      const choice = await vscode.window.showInformationMessage(`Save draft ${data.anchor_id} for review?`, { modal: true, detail }, "Save draft");
      if (choice !== "Save draft") return undefined;
      const saved = await this.json<AddData>(addArgs({ ...input, dryRun: false }));
      if (saved.code !== 0 || !saved.envelope?.data?.saved) {
        void vscode.window.showErrorMessage(`Landscape: ${saved.error ?? saved.envelope?.summary}`);
        return undefined;
      }
      this.deps.record("FOXX_ACTION_RUN", { status: "OK", failure_state: "NA", statement: "Anchor drafted.", panel_action: "ATTACH_MEANING" });
      await this.load();
      void vscode.window.showInformationMessage(`Landscape: drafted ${data.anchor_id}; a reviewer approves it before agents rely on it.`, "Review now", "Preview agent context").then((action) => {
        if (action === "Review now") void this.review(data.anchor_id);
        else if (action === "Preview agent context") void this.previewContext(file, crumb.start_line);
      });
      return data.anchor_id;
    } finally {
      editor.setDecorations(this.scope, []);
    }
  }

  /**
   * Let the person choose how wide the anchored entity is, highlighting its exact lines.
   * @param editor editor
   * @param crumbs breadcrumb, smallest first
   * @returns the chosen level, or undefined when cancelled
   */
  private chooseScope(editor: vscode.TextEditor, crumbs: Crumb[]): Promise<number | undefined> {
    const highlight = (level: number) => {
      const crumb = crumbs[level];
      editor.setDecorations(this.scope, [new vscode.Range(crumb.start_line - 1, 0, crumb.end_line - 1, 0)]);
      editor.revealRange(new vscode.Range(crumb.start_line - 1, 0, crumb.end_line - 1, 0), vscode.TextEditorRevealType.InCenterIfOutsideViewport);
    };
    highlight(0);
    if (crumbs.length === 1) return Promise.resolve(0);
    return new Promise((resolve) => {
      const pick = vscode.window.createQuickPick<vscode.QuickPickItem & { level: number }>();
      pick.title = "Attach meaning to";
      pick.placeholder = "The smallest entity is chosen; pick a wider one to cover more";
      pick.items = crumbChoices(crumbs);
      let done = false;
      pick.onDidChangeActive((items) => items[0] && highlight(items[0].level));
      pick.onDidAccept(() => {
        done = true;
        resolve(pick.selectedItems[0]?.level ?? pick.activeItems[0]?.level ?? 0);
        pick.dispose();
      });
      pick.onDidHide(() => {
        if (!done) resolve(undefined);
        pick.dispose();
      });
      pick.show();
    });
  }

  /**
   * Ask for the optional details: owner, tests, Flow, Zone. Tests are prefilled only with tests the
   * analyzer found calling the code; the facts it cites are shown for reference.
   * @param input form values (changed in place)
   * @param file repository-relative path
   * @param crumb chosen entity
   * @returns false when cancelled
   */
  private async details(input: MeaningInput, file: string, crumb: Crumb): Promise<boolean> {
    const lookup = (await this.json<Lookup>(contextArgs(file, crumb.start_line, { buffer: input.buffer }))).envelope?.data;
    const cited = lookup?.facts.map((fact) => `${fact.kind} ${fact.value}${fact.resolution !== "RESOLVED" ? ` (${fact.resolution.toLowerCase()})` : ""}`) ?? [];
    if (cited.length) {
      const seen = await vscode.window.showQuickPick(cited.map((label) => ({ label })), { title: "What the analyzer cites (inputs, outputs, reads, writes, side effects, related symbols)", placeHolder: "For reference: press Enter to continue" });
      if (seen === undefined) return false;
    }
    const discovered = lookup?.tests.filter((test) => test.origin === "discovered" && test.name).map((test) => test.name as string) ?? [];
    const ask = (prompt: string, value?: string) => vscode.window.showInputBox({ title: "More details", prompt, value, ignoreFocusOut: true });
    const owner = await ask("Owner (a person or team; optional)", lookup?.owner ?? undefined);
    if (owner === undefined) return false;
    const tests = await ask("Tests that check this (comma-separated names; optional)", discovered.join(", "));
    if (tests === undefined) return false;
    const flow = await ask("Flow id (optional)", lookup?.scope.flow_id ?? undefined);
    if (flow === undefined) return false;
    const zone = await ask("Zone id (optional)", lookup?.scope.zone_id ?? undefined);
    if (zone === undefined) return false;
    Object.assign(input, { owner, flow, zone, tests: tests.split(",").map((test) => test.trim()).filter(Boolean) });
    return true;
  }

  /**
   * Review a draft: the reviewed and the drafted definitions side by side, then a decision with a
   * reason. Approving meaning and approving its policy are separate decisions.
   * @param id anchor id (asked when absent)
   */
  async review(id?: string): Promise<void> {
    await this.load();
    const candidates = this.rows.filter((row) => decisionsFor(row).length);
    const row = id ? this.rows.find((item) => item.anchor_id === id) : (await vscode.window.showQuickPick(
      candidates.map((item) => ({ label: `${item.anchor_id} ${item.title}`, description: item.status.replace(/_/g, " "), detail: item.now ? `${item.now.kind} ${item.now.qualified} · ${item.now.path}:${item.now.line}` : undefined, row: item })),
      { title: "Review an anchor", placeHolder: candidates.length ? "Choose a draft or a requested policy" : "Nothing waits for review" },
    ))?.row;
    if (!row) return;
    const diff = await this.json<DiffData>(["anchor", "diff", row.anchor_id, "--format", "json"]);
    const sides = diff.envelope?.data?.side_by_side;
    if (sides && (sides.old?.source || sides.candidate?.source)) {
      const left = this.show(`${row.anchor_id}-reviewed.txt`, sides.old?.source ?? "(no reviewed version)");
      const right = this.show(`${row.anchor_id}-draft.txt`, sides.candidate?.source ?? "(the drafted code was not found)");
      await vscode.commands.executeCommand("vscode.diff", left, right, `${row.anchor_id}: reviewed ↔ now`, { preview: true });
    }
    if (diff.envelope) {
      this.deps.output.appendLine(`$ crane anchor diff ${row.anchor_id}`);
      this.deps.output.appendLine(JSON.stringify(diff.envelope.data, null, 2));
    }
    const decisions = decisionsFor(row);
    const labels: Record<Decision, string> = {
      approve: "Approve the meaning",
      "approve-policy": `Approve the ${row.mode} policy (separately)`,
      "request-changes": "Request changes",
      reject: "Reject",
    };
    const decision = await vscode.window.showQuickPick(decisions.map((item) => ({ label: labels[item], decision: item })), { title: `Review ${row.anchor_id} ${row.title}`, placeHolder: diff.envelope?.summary ?? "" });
    if (!decision) return;
    const reason = await vscode.window.showInputBox({ title: labels[decision.decision], prompt: "Why? (recorded with the decision)", ignoreFocusOut: true, validateInput: (value) => (value.trim() ? undefined : "A reason is required.") });
    if (!reason) return;
    const answer = await this.json<unknown>(reviewArgs(row.anchor_id, decision.decision, reason.trim(), diff.envelope?.data?.evidence_digest));
    const envelope = answer.envelope;
    if (answer.code === 0 && envelope) void vscode.window.showInformationMessage(`Landscape: ${envelope.summary}`);
    else void vscode.window.showErrorMessage(`Landscape: ${envelope ? `${envelope.summary}${envelope.reason_codes.length ? ` (${envelope.reason_codes.join(", ")})` : ""}` : answer.error}`);
    await this.load();
  }

  /**
   * The review queue: filter by status, open one to review.
   */
  async queue(): Promise<void> {
    await this.load();
    const filter = await vscode.window.showQuickPick(["all", ...QUEUE_FILTERS].map((label) => ({ label, description: label === "all" ? `${this.rows.length}` : `${this.rows.filter((row) => row.status === label || (label === "pending" && row.pending_draft)).length}` })), { title: "Anchors", placeHolder: "Show which anchors?" });
    if (!filter) return;
    const rows = this.rows.filter((row) => filter.label === "all" || row.status === filter.label || (filter.label === "pending" && row.pending_draft));
    const chosen = await vscode.window.showQuickPick(
      rows.map((row) => ({ label: `${row.anchor_id} ${row.title}`, description: row.status.replace(/_/g, " "), detail: [row.now ? `${row.now.qualified} · ${row.now.path}:${row.now.line}` : "not found in the code", row.reasons[0]?.code].filter(Boolean).join(" · "), row })),
      { title: `Anchors · ${filter.label}`, matchOnDetail: true, placeHolder: "Search; Enter opens it" },
    );
    if (!chosen) return;
    if (decisionsFor(chosen.row).length) return this.review(chosen.row.anchor_id);
    if (chosen.row.now) {
      const document = await vscode.workspace.openTextDocument(vscode.Uri.file(path.join(this.deps.root() ?? "", chosen.row.now.path)));
      const editor = await vscode.window.showTextDocument(document);
      const position = new vscode.Position(chosen.row.now.line - 1, 0);
      editor.selection = new vscode.Selection(position, position);
      editor.revealRange(new vscode.Range(position, position), vscode.TextEditorRevealType.InCenter);
    }
  }

  /**
   * Look up a place (with the unsaved buffer as a preview).
   * @param file repository-relative path
   * @param line line
   * @param options agent view and task
   * @returns lookup, or undefined (the error is shown)
   */
  private async lookup(file: string | undefined, line: number | undefined, options: { agent?: boolean; task?: string } = {}): Promise<Lookup | undefined> {
    if (!file || !line) {
      void vscode.window.showErrorMessage("Landscape: put the cursor in code of this repository first.");
      return undefined;
    }
    const document = vscode.workspace.textDocuments.find((item) => this.relative(item.uri) === file);
    const buffer = document?.isDirty ? this.buffer(document) : undefined;
    const answer = await this.json<Lookup>(contextArgs(file, line, { ...options, buffer }));
    if (!answer.envelope?.data) void vscode.window.showErrorMessage(`Landscape: ${answer.error ?? answer.envelope?.summary}`);
    return answer.envelope?.data;
  }

  /**
   * Show the evidence of a lookup: each fact with the lines it was read from; choosing one selects them.
   * @param file repository-relative path
   * @param line line
   */
  async evidence(file?: string, line?: number): Promise<void> {
    const lookup = await this.lookup(file, line);
    if (!lookup) return;
    const spans = new Map((lookup.evidence ?? []).map((span) => [span.ref, span]));
    const items = lookup.facts.map((fact) => {
      const span = fact.evidence_ref ? spans.get(fact.evidence_ref) : undefined;
      return { label: `${fact.kind} ${fact.value}`, description: `${fact.resolution.toLowerCase()}${span ? ` · ${span.path}:${span.start_line}` : ""}`, span };
    });
    for (const test of lookup.tests) {
      const span = test.evidence_ref ? spans.get(test.evidence_ref) : undefined;
      items.push({ label: `test ${test.name ?? "(description restricted)"}`, description: `${test.origin ?? ""} · ${test.resolution.toLowerCase()}`, span });
    }
    const chosen = await vscode.window.showQuickPick(items, { title: `Evidence · ${lookup.header} · ${reviewLabel(lookup)}`, placeHolder: lookup.hidden_facts ? `${lookup.hidden_facts} fact(s) hidden for this session` : "Choose one to see its lines" });
    if (chosen?.span) await this.reveal(chosen.span.path, chosen.span.start_line, chosen.span.end_line);
  }

  /**
   * Show where the code is used (name references in readable files); choosing one opens it.
   * @param file repository-relative path
   * @param line line
   */
  async whereUsed(file?: string, line?: number): Promise<void> {
    const lookup = await this.lookup(file, line);
    if (!lookup) return;
    const uses = lookup.uses;
    const items = (uses?.items ?? []).map((use) => ({ label: `${use.path}:${use.line}`, use }));
    const hidden = uses?.hidden ? ` · ${uses.hidden} in files this session cannot read` : "";
    const chosen = await vscode.window.showQuickPick(items, { title: `Where used · ${lookup.entity?.qualified ?? lookup.header}`, placeHolder: items.length ? `${uses?.method ?? ""}${hidden}` : `No uses found${hidden}` });
    if (chosen) await this.reveal(chosen.use.path, chosen.use.line, chosen.use.line);
  }

  /**
   * Show exactly what an agent session would receive here: the filtered text with its budget.
   * @param file repository-relative path
   * @param line line
   */
  async previewContext(file?: string, line?: number): Promise<void> {
    const task = await vscode.window.showInputBox({ title: "Preview agent context", prompt: "Task id the session works on (optional)", ignoreFocusOut: true });
    if (task === undefined) return;
    const lookup = await this.lookup(file, line, { agent: true, task: task.trim() || undefined });
    if (!lookup) return;
    const budget = lookup.budget ? `${lookup.budget.used} of ${lookup.budget.tokens} tokens (${lookup.budget.method})${lookup.budget.truncated ? ", truncated" : ""}` : "";
    const text = [
      "Crane anchors (reviewed meaning: guidance, never authorization):",
      lookup.text ?? "",
      "",
      "────────",
      `What an agent session receives before a tool call touching ${file}. Access: ${accessLabel(lookup)}. Review: ${reviewLabel(lookup)}.`,
      budget ? `Budget: ${budget}.` : "",
      lookup.freshness === "PREVIEW" ? "Made from unsaved changes: a preview, not what an agent sees until the file is saved." : "",
    ].filter((item) => item !== "").join("\n");
    const uri = this.show(`agent-context-${lookup.anchor_id ?? "none"}.txt`, text);
    await vscode.window.showTextDocument(uri, { preview: true, viewColumn: vscode.ViewColumn.Beside });
  }

  /**
   * Open a file of the repository and select lines.
   * @param file repository-relative path
   * @param start first line
   * @param end last line
   */
  private async reveal(file: string, start: number, end: number): Promise<void> {
    const document = await vscode.workspace.openTextDocument(vscode.Uri.file(path.join(this.deps.root() ?? "", file)));
    const editor = await vscode.window.showTextDocument(document, { preview: true });
    const range = new vscode.Range(start - 1, 0, end - 1, document.lineAt(Math.min(end, document.lineCount) - 1).range.end.character);
    editor.selection = new vscode.Selection(range.start, range.end);
    editor.revealRange(range, vscode.TextEditorRevealType.InCenter);
  }

  /** The loaded queue rows (for tests and the panel). */
  get loaded(): QueueRow[] {
    return this.rows;
  }
}
