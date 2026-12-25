// Flow contracts in the editor: the last contract result on this machine ('crane flow contract
// explain') underlined at the earliest actionable place of each failure, with the path,
// condition, counterexample or gap as related information. Saving a file inside an active
// contract's scope recomputes the static rules ('crane flow contract verify --stage post-edit
// --no-tests'), the same post-edit decision point agents get. A stale result shows as information
// with why it is stale, never as current. Code actions: Open source (where the path starts), Run
// the contract's tests (in a terminal the person sees), and Request owner review (the request
// text, which grants nothing). Crane decides; the editor only shows what it said.

import * as fs from "fs";
import * as path from "path";
import * as vscode from "vscode";

import { Envelope, parseEnvelope } from "./core/bricks";
import { CraneResult } from "./core/crane";
import { ContractDiagnostic, ContractResult, diagnosticsFrom, ExplainData, inScope, quickActions } from "./core/contracts";

/** What the contract diagnostics need from the rest of Landscape. */
export interface ContractEditorDeps {
  /** Run Crane in the repository (undefined without one). */
  crane(args: string[]): Promise<CraneResult | undefined>;
  /** The repository root. */
  root(): string | undefined;
  /** Type a Crane command line (after the executable) into a terminal; with run, press Enter too. */
  terminal(line: string, run: boolean): void;
  /** Show Markdown beside the editor. */
  markdown(text: string): Promise<void>;
  /** Record an editor event. */
  record(name: string, fields: Record<string, string | number | boolean | undefined>): void;
}

/**
 * The range of a line's text, from its first non-blank character to its end (a range past the end
 * of the line does not survive VS Code's range validation in every API).
 * @param file absolute path
 * @param line 0-based line
 * @returns range
 */
function lineRange(file: string, line: number): vscode.Range {
  let text = "";
  try {
    text = fs.readFileSync(file, "utf8").split(/\r?\n/)[line] ?? "";
  } catch {
    text = "";
  }
  const start = text.length - text.trimStart().length;
  return new vscode.Range(line, start, line, Math.max(start + 1, text.trimEnd().length));
}

/** The source label of contract diagnostics. */
export const CONTRACT_SOURCE = "crane contracts";

/**
 * The key of a shown result: VS Code hands code-action providers copies of diagnostics, so the
 * result is found again by file, line and code rather than carried on the diagnostic object.
 * @param uri file
 * @param line 0-based line
 * @param code diagnostic code
 * @returns key
 */
function keyOf(uri: vscode.Uri, line: number, code: unknown): string {
  // Windows paths compare without case (a drive letter can arrive as d: or D:)
  const file = process.platform === "win32" ? uri.fsPath.toLowerCase() : uri.fsPath;
  return `${file}#${line}#${String(code)}`;
}

/** The contract diagnostics and their code actions. */
export class ContractEditor implements vscode.CodeActionProvider {
  static readonly providedCodeActionKinds = [vscode.CodeActionKind.QuickFix];

  private readonly collection = vscode.languages.createDiagnosticCollection("crane-contracts");
  /** Scopes of the active contracts (recomputing on save only inside them). */
  private scopes: string[] = [];
  /** The result behind each diagnostic shown. */
  private readonly shown = new Map<string, ContractResult>();
  /** Results with no place in the code (shown in the panel and the status line). */
  unplaced: ContractResult[] = [];
  private busy = false;
  private readonly changed = new vscode.EventEmitter<void>();
  /** Fires after the diagnostics changed. */
  readonly onDidChange = this.changed.event;

  /**
   * Create the controller.
   * @param deps the rest of Landscape
   */
  constructor(private readonly deps: ContractEditorDeps) {}

  /**
   * Register the diagnostics, code actions, commands and the save listener.
   * @param context extension context
   */
  register(context: vscode.ExtensionContext): void {
    context.subscriptions.push(
      this.collection,
      this.changed,
      vscode.languages.registerCodeActionsProvider({ scheme: "file" }, this, { providedCodeActionKinds: ContractEditor.providedCodeActionKinds }),
      vscode.commands.registerCommand("foxx.contracts.refresh", () => this.refresh()),
      vscode.commands.registerCommand("foxx.contracts.open", (file: unknown, line: unknown) => (typeof file === "string" ? this.open(file, Number(line) || 1) : undefined)),
      vscode.commands.registerCommand("foxx.contracts.runTests", (args: unknown) => this.runTests(args)),
      vscode.commands.registerCommand("foxx.contracts.requestReview", (args: unknown) => this.requestReview(args)),
      vscode.workspace.onDidSaveTextDocument((document) => this.saved(document)),
    );
    if (this.deps.root()) void this.refresh();
  }

  /**
   * Read the active contracts' scopes and the last result, and show it.
   * @returns nothing
   */
  async refresh(): Promise<void> {
    const listed = await this.json<{ contracts?: { state: string; scope?: string[] }[] }>(["flow", "contract", "list"]);
    this.scopes = (listed?.data?.contracts ?? []).filter((row) => row.state === "active").flatMap((row) => row.scope ?? []);
    const explained = await this.json<ExplainData>(["flow", "contract", "explain"]);
    this.collection.clear();
    this.shown.clear();
    this.unplaced = [];
    const data = explained?.data;
    if (data && Array.isArray(data.results)) this.show(diagnosticsFrom(data, data.stale ? data.stale_reasons : []));
    this.changed.fire();
  }

  /**
   * Show diagnostics: one per result, at its file and line, with the path as related information.
   * @param found placed and unplaced results
   */
  private show(found: { placed: ContractDiagnostic[]; unplaced: ContractResult[] }): void {
    const root = this.deps.root();
    if (!root) return;
    this.unplaced = found.unplaced;
    const byFile = new Map<string, vscode.Diagnostic[]>();
    for (const item of found.placed) {
      const uri = vscode.Uri.file(path.join(root, item.file));
      const range = lineRange(path.join(root, item.file), item.line - 1);
      const severity = item.severity === "error" ? vscode.DiagnosticSeverity.Error : item.severity === "warning" ? vscode.DiagnosticSeverity.Warning : vscode.DiagnosticSeverity.Information;
      const diagnostic = new vscode.Diagnostic(range, item.message, severity);
      diagnostic.source = CONTRACT_SOURCE;
      diagnostic.code = item.code;
      this.shown.set(keyOf(uri, item.line - 1, item.code), item.result);
      diagnostic.relatedInformation = item.related.map((step) => new vscode.DiagnosticRelatedInformation(new vscode.Location(vscode.Uri.file(path.join(root, step.file)), new vscode.Position(step.line - 1, 0)), step.message));
      const list = byFile.get(uri.toString()) ?? [];
      list.push(diagnostic);
      byFile.set(uri.toString(), list);
    }
    for (const [uri, list] of byFile) this.collection.set(vscode.Uri.parse(uri), list);
  }

  /**
   * After a save inside an active contract's scope, recompute the static rules (post-edit).
   * @param document the saved document
   */
  private async saved(document: vscode.TextDocument): Promise<void> {
    const root = this.deps.root();
    if (!root || document.uri.scheme !== "file" || !this.scopes.length || this.busy) return;
    if (!vscode.workspace.getConfiguration("foxx").get<boolean>("contracts.recomputeOnSave", true)) return;
    const file = path.relative(root, document.uri.fsPath).split(path.sep).join("/");
    if (file.startsWith("..") || !inScope(file, this.scopes)) return;
    this.busy = true;
    try {
      const result = await this.deps.crane(["flow", "contract", "verify", "--stage", "post-edit", "--no-tests", "--format", "json"]);
      const envelope = result ? parseEnvelope<{ report?: { passes?: boolean } }>(result.stdout) : undefined;
      this.deps.record("FOXX_CONTRACTS_RECOMPUTED", { status: envelope?.status?.toUpperCase(), statement: envelope?.summary, saved_file: file });
      await this.refresh();
    } finally {
      this.busy = false;
    }
  }

  /**
   * The code actions of a contract diagnostic.
   * The contract diagnostics on the requested lines come from this controller's own collection:
   * VS Code does not always pass them in the context (a 'vscode.executeCodeActionProvider' request
   * gets none), and the ones it passes are copies.
   * @param document document
   * @param range the requested range
   * @param _context the diagnostics VS Code passed
   * @returns actions
   */
  provideCodeActions(document: vscode.TextDocument, range: vscode.Range, _context: vscode.CodeActionContext): vscode.CodeAction[] {
    const out: vscode.CodeAction[] = [];
    const here = (this.collection.get(document.uri) ?? []).filter((item) => item.range.start.line >= range.start.line && item.range.start.line <= range.end.line);
    for (const diagnostic of here) {
      const result = this.shown.get(keyOf(document.uri, diagnostic.range.start.line, diagnostic.code));
      if (diagnostic.source !== CONTRACT_SOURCE || !result) continue;
      for (const action of quickActions(result)) {
        const item = new vscode.CodeAction(`${result.rule}: ${action.title}`, vscode.CodeActionKind.QuickFix);
        item.diagnostics = [diagnostic];
        item.command =
          action.kind === "open"
            ? { title: action.title, command: "foxx.contracts.open", arguments: [action.file, action.line] }
            : action.kind === "run"
              ? { title: action.title, command: "foxx.contracts.runTests", arguments: [action.args] }
              : { title: action.title, command: "foxx.contracts.requestReview", arguments: [action.args] };
        out.push(item);
      }
    }
    return out;
  }

  /**
   * Open a repository-relative file at a line.
   * @param file file
   * @param line 1-based line
   */
  async open(file: string, line: number): Promise<void> {
    const root = this.deps.root();
    if (!root) return;
    const absolute = path.resolve(root, file);
    if (!absolute.startsWith(path.resolve(root))) return;
    const position = new vscode.Position(Math.max(0, line - 1), 0);
    await vscode.window.showTextDocument(vscode.Uri.file(absolute), { preview: false, selection: new vscode.Range(position, position) });
  }

  /**
   * Run the contract's tests in a terminal the person sees.
   * @param args arguments after "crane" (from the result's action)
   */
  private runTests(args: unknown): void {
    if (!Array.isArray(args) || args[0] !== "flow" || args[1] !== "contract" || args[2] !== "verify" || !args.every((word) => typeof word === "string" && /^[\w.:@/-]+$/.test(word))) return;
    this.deps.terminal((args as string[]).join(" "), true);
  }

  /**
   * Ask Crane for the owner review request of a rule and show it (nothing is granted or sent).
   * @param args arguments after "crane" (from the result's action)
   */
  private async requestReview(args: unknown): Promise<void> {
    if (!Array.isArray(args) || args[0] !== "flow" || args[1] !== "contract" || args[2] !== "explain" || !args.every((word) => typeof word === "string")) return;
    const found = await this.json<{ review_request?: string }>(args as string[]);
    const request = found?.data?.review_request;
    if (!request) {
      void vscode.window.setStatusBarMessage(`Landscape: ${found?.summary ?? "Crane gave no review request"}`, 6000);
      return;
    }
    await this.deps.markdown(["# Owner review request", "", "Copy this into the pull request or send it to the contract's owner. Requesting review grants nothing; only an admin can sign off or sign an exception.", "", "```", request.trim(), "```"].join("\n"));
  }

  /**
   * Run a Crane command with JSON output and read its envelope.
   * @param args arguments after "crane"
   * @returns envelope, or undefined
   */
  private async json<T>(args: string[]): Promise<Envelope<T> | undefined> {
    const result = await this.deps.crane(args.concat(["--format", "json"]));
    return result ? parseEnvelope<T>(result.stdout) : undefined;
  }
}
