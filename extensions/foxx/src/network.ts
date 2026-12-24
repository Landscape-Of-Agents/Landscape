// The governed agent network in VS Code: a sidebar view with the current agent (the node this
// window acts as, setting foxx.networkNode), its compact inbox, and each message's thread.
// "Request inspection" from a selection or the file's diff asks a reviewer to inspect the exact
// patch (recipient, scope, patch digest, due time, question), with a preview before anything is
// sent. A reviewer's request offers Inspect diff, Request changes, and Return finding.
// Every action runs the Crane CLI ('crane inbox', 'crane message ...', 'crane agent list') as the
// chosen node, with the credential an admin issued on this machine; nothing here grants authority.
// The view refreshes quietly while visible and never while the person is typing: new messages only
// update the view's badge, never a pop-up.

import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import * as vscode from "vscode";

import { CraneResult } from "./core/crane";
import {
  acceptArgs,
  AgentRow,
  agentsArgs,
  artifactArgs,
  artifactDigest,
  contextArgs,
  Envelope,
  InboxData,
  InboxItem,
  inboxArgs,
  InspectionRequest,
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
} from "./core/network";

/** What the network view needs from the extension. */
export interface NetworkDeps {
  /** Run Crane in the repository (undefined when there is none). */
  crane(args: string[]): Promise<CraneResult | undefined>;
  /** Run git in the repository; undefined when it fails. */
  git(args: string[]): Promise<string | undefined>;
  /** The repository root. */
  root(): string | undefined;
  /** The Landscape output channel. */
  output: vscode.OutputChannel;
  /** Record an editor event (best effort). */
  record(name: string, fields: Record<string, string | number | boolean | undefined>): void;
}

/** A node of the tree. */
type Entry =
  | { type: "agent"; agent?: AgentRow; node?: string; problem?: string }
  | { type: "item"; item: InboxItem }
  | { type: "thread"; item: InboxItem }
  | { type: "note"; text: string; tooltip?: string };

/** The lease a reviewer took on a request, kept for its reply. */
interface Held {
  lease: number;
  digest?: string;
  context?: boolean;
}

const POLL_MS = 20_000;

/** The Agent Network view and its commands. */
export class Network implements vscode.TreeDataProvider<Entry> {
  static readonly viewId = "foxx.network";
  private readonly changed = new vscode.EventEmitter<Entry | undefined>();
  readonly onDidChangeTreeData = this.changed.event;
  private view?: vscode.TreeView<Entry>;
  private agents: AgentRow[] = [];
  private inbox?: InboxData;
  private items: InboxItem[] = [];
  private problem?: string;
  private lastEditAt = 0;
  private seen = new Set<string>();
  private held = new Map<string, Held>();
  private timer?: NodeJS.Timeout;
  private loading = false;

  constructor(private readonly deps: NetworkDeps) {}

  /** The node this window acts as. */
  private node(): string {
    return vscode.workspace.getConfiguration("foxx").get<string>("networkNode", "").trim();
  }

  /**
   * Register the view, the commands, and the quiet refresh.
   * @param context extension context
   */
  register(context: vscode.ExtensionContext): void {
    const register = (command: string, callback: (...args: unknown[]) => unknown) => context.subscriptions.push(vscode.commands.registerCommand(command, callback));
    this.view = vscode.window.createTreeView(Network.viewId, { treeDataProvider: this, showCollapseAll: true });
    context.subscriptions.push(this.view);
    register("foxx.network.refresh", () => this.load(true));
    register("foxx.network.chooseAgent", () => this.chooseAgent());
    register("foxx.network.requestInspection", (uri) => this.requestInspection(uri instanceof vscode.Uri ? uri : undefined));
    register("foxx.network.inspectDiff", (entry) => this.inspect(this.itemOf(entry)));
    register("foxx.network.requestChanges", (entry) => this.answer(this.itemOf(entry), "changes_requested"));
    register("foxx.network.returnFinding", (entry) => this.answer(this.itemOf(entry)));
    context.subscriptions.push(
      vscode.workspace.onDidChangeTextDocument((event) => { if (event.contentChanges.length) this.lastEditAt = Date.now(); }),
      vscode.workspace.onDidChangeConfiguration((event) => { if (event.affectsConfiguration("foxx.networkNode")) void this.load(true); }),
      this.view.onDidChangeVisibility((event) => { if (event.visible) void this.load(); }),
      { dispose: () => this.timer && clearInterval(this.timer) },
    );
    this.timer = setInterval(() => {
      if (this.view?.visible && vscode.window.state.focused && mayUpdate(this.lastEditAt, Date.now())) void this.load();
    }, POLL_MS);
    void this.load(true);
  }

  /** The message a command was given (a tree entry or a message id), or the selected one. */
  private itemOf(entry: unknown): InboxItem | undefined {
    if (entry && typeof entry === "object" && "item" in (entry as Entry)) return (entry as { item: InboxItem }).item;
    if (typeof entry === "string") return this.items.find((item) => item.message_id === entry);
    const selected = this.view?.selection[0];
    return selected && "item" in selected ? selected.item : undefined;
  }

  /**
   * Read the agents and the current node's inbox. Delivery is at least once, so reading the inbox
   * here counts as a delivery the agent acknowledges when it acts.
   * @param force refresh even while a load runs
   */
  async load(force = false): Promise<void> {
    if (this.loading && !force) return;
    this.loading = true;
    try {
      const listed = await this.deps.crane(agentsArgs());
      const agents = listed && parseEnvelope<{ agents?: AgentRow[]; refusal?: { code: string; message: string; next: string } }>(listed.stdout);
      if (!listed) { this.problem = "Open a repository to use the agent network."; this.agents = []; }
      else if (!agents) { this.problem = (listed.stderr || listed.stdout).trim() || "Crane printed no JSON"; this.agents = []; }
      else if (agents.data?.refusal) { this.problem = agents.data.refusal.code === "NETWORK_NOT_ENABLED" ? "This repository has not enabled the agent network. An owner starts with 'crane network init --preset review'." : refusalText(agents); this.agents = []; }
      else { this.problem = undefined; this.agents = agents.data?.agents ?? []; }
      const node = this.node();
      this.inbox = undefined;
      if (node && !this.problem) {
        const result = await this.deps.crane(inboxArgs(node));
        const envelope = result && parseEnvelope<InboxData & { refusal?: { code: string; message: string; next: string } }>(result.stdout);
        if (envelope?.data && !envelope.data.refusal) this.inbox = envelope.data;
        else this.problem = refusalText(envelope as Envelope<{ refusal?: { code: string; message: string; next: string } }> | undefined);
      }
      const items = this.inbox ? this.inbox.open : [];
      for (const item of items) this.items = this.items.filter((known) => known.message_id !== item.message_id).concat([item]);
      this.items = this.items.filter((item) => items.some((open) => open.message_id === item.message_id) || item.from === node);
      const fresh = items.filter((item) => !this.seen.has(item.message_id));
      for (const item of fresh) this.seen.add(item.message_id);
      if (this.view) this.view.badge = items.length ? { value: items.length, tooltip: `${items.length} open message(s) for ${node}` } : undefined;
      if (this.view) this.view.message = node ? undefined : "Choose the agent this window acts as.";
      this.changed.fire(undefined);
    } finally {
      this.loading = false;
    }
  }

  getTreeItem(entry: Entry): vscode.TreeItem {
    if (entry.type === "agent") {
      const node = this.node();
      const item = new vscode.TreeItem(node ? `Acting as ${node}` : "No agent chosen", vscode.TreeItemCollapsibleState.None);
      item.description = entry.agent ? `${entry.agent.role} · ${presenceLabel(entry.agent)}` : entry.problem ?? (node ? "not a node of the signed topology" : "");
      item.tooltip = entry.agent ? `${entry.agent.id}: may ${entry.agent.operations.join(", ")}\nWrites ${entry.agent.write_scopes.join(", ") || "nothing"}\nQueue ${entry.agent.queue_depth} · work ${entry.agent.work.replace(/_/g, " ")}` : entry.problem;
      item.iconPath = new vscode.ThemeIcon("account");
      item.command = { command: "foxx.network.chooseAgent", title: "Choose agent" };
      item.contextValue = "networkAgent";
      return item;
    }
    if (entry.type === "note") {
      const item = new vscode.TreeItem(entry.text, vscode.TreeItemCollapsibleState.None);
      item.tooltip = entry.tooltip ?? entry.text;
      item.iconPath = new vscode.ThemeIcon("info");
      return item;
    }
    const me = this.node();
    const text = itemText(entry.item, me);
    if (entry.type === "thread") {
      const item = new vscode.TreeItem(`${entry.item.message_id} ${text.label}`, vscode.TreeItemCollapsibleState.None);
      item.description = stateLabel(entry.item.state);
      item.tooltip = text.tooltip;
      return item;
    }
    const thread = threadOf(this.items, entry.item.thread_id);
    const item = new vscode.TreeItem(text.label, thread.length > 1 ? vscode.TreeItemCollapsibleState.Collapsed : vscode.TreeItemCollapsibleState.None);
    item.description = text.description;
    item.tooltip = text.tooltip;
    item.iconPath = new vscode.ThemeIcon(entry.item.state === "WAITING_FOR_AGENT" ? "clock" : entry.item.kind.endsWith("request") ? "mail" : "comment");
    const actions = reviewerActions(entry.item, me, this.agents.find((agent) => agent.id === me)?.operations ?? []);
    item.contextValue = actions.some((action) => action.enabled) ? "networkRequest" : "networkMessage";
    return item;
  }

  getChildren(entry?: Entry): Entry[] {
    if (!entry) {
      const node = this.node();
      const agent = this.agents.find((row) => row.id === node);
      const rows: Entry[] = [{ type: "agent", agent, node, problem: this.problem }];
      if (this.problem) return rows.concat([{ type: "note", text: this.problem }]);
      if (!node) return rows.concat([{ type: "note", text: "Choose the agent this window acts as to see its inbox." }]);
      const open = (this.inbox?.open ?? []).slice().sort((a, b) => a.sequence - b.sequence);
      if (!open.length) return rows.concat([{ type: "note", text: "Nothing waiting." }]);
      if (this.inbox?.backpressure) rows.push({ type: "note", text: "Too many messages in flight: finish some before more are delivered." });
      return rows.concat(open.map((item) => ({ type: "item", item }) as Entry));
    }
    if (entry.type === "item") return threadOf(this.items, entry.item.thread_id).filter((item) => item.message_id !== entry.item.message_id).map((item) => ({ type: "thread", item }));
    return [];
  }

  /** Choose the node this window acts as. */
  private async chooseAgent(): Promise<void> {
    if (!this.agents.length) await this.load(true);
    if (!this.agents.length) { void vscode.window.showInformationMessage(this.problem ?? "No agents in the signed topology."); return; }
    const picked = await vscode.window.showQuickPick(
      this.agents.map((agent) => ({ label: agent.id, description: `${agent.role} · ${agent.provider}`, detail: `${presenceLabel(agent)} · queue ${agent.queue_depth}${agent.credential ? "" : " · no credential issued on this machine"}` })),
      { title: "Act as which agent?", placeHolder: "Its credential must have been issued on this machine ('crane agent credential NODE')" },
    );
    if (!picked) return;
    await vscode.workspace.getConfiguration("foxx").update("networkNode", picked.label, vscode.ConfigurationTarget.Workspace);
    await this.load(true);
  }

  /**
   * Ask a reviewer to inspect the exact patch of the current file (its diff against HEAD, or the
   * selection's lines of it), after a preview of everything that will be sent.
   * @param uri file from a context menu (else the active editor)
   */
  private async requestInspection(uri?: vscode.Uri): Promise<void> {
    const root = this.deps.root();
    const from = this.node();
    if (!root) return;
    if (!from) { await this.chooseAgent(); if (!this.node()) return; }
    const me = this.node();
    const editor = vscode.window.activeTextEditor;
    const file = uri ?? editor?.document.uri;
    if (!file || file.scheme !== "file") { void vscode.window.showWarningMessage("Open the changed file first."); return; }
    const relative = path.relative(root, file.fsPath).split(path.sep).join("/");
    if (editor && editor.document.uri.fsPath === file.fsPath && editor.document.isDirty) { void vscode.window.showWarningMessage("Save the file first: the reviewer inspects the patch of what is saved."); return; }
    // The committed revision and the patch that produced it, or the uncommitted diff
    let patch = (await this.deps.git(["diff", "--", relative])) ?? "";
    let revision = (await this.deps.git(["rev-parse", "--short", "HEAD"]))?.trim() ?? "";
    if (!patch.trim()) {
      patch = (await this.deps.git(["diff", "HEAD~1", "HEAD", "--", relative])) ?? "";
      if (!patch.trim()) { void vscode.window.showWarningMessage(`${relative} has no change against HEAD or in the last commit.`); return; }
    } else {
      const commit = await vscode.window.showWarningMessage(`${relative} has uncommitted changes. Reviews name a revision, so commit first.`, { modal: true }, "I committed it");
      if (commit !== "I committed it") return;
      patch = (await this.deps.git(["diff", "HEAD~1", "HEAD", "--", relative])) ?? "";
      revision = (await this.deps.git(["rev-parse", "--short", "HEAD"]))?.trim() ?? "";
      if (!patch.trim()) { void vscode.window.showWarningMessage("The last commit does not change this file."); return; }
    }
    const reviewers = this.agents.filter((agent) => agent.id !== me && agent.subscribes.includes("inspection.request"));
    if (!reviewers.length) { void vscode.window.showWarningMessage("No node of the signed topology accepts inspection requests."); return; }
    const to = reviewers.length === 1 ? reviewers[0] : (await vscode.window.showQuickPick(reviewers.map((agent) => ({ label: agent.id, description: `${agent.role} · ${presenceLabel(agent)}`, agent })), { title: "Who should inspect it?" }))?.agent;
    if (!to) return;
    const selection = editor && editor.document.uri.fsPath === file.fsPath && !editor.selection.isEmpty ? `lines ${editor.selection.start.line + 1}-${editor.selection.end.line + 1}` : "";
    const question = await vscode.window.showInputBox({ title: "Question for the reviewer", prompt: "What should the reviewer check?", value: selection ? `Does the change at ${relative} ${selection} preserve the intended behavior?` : "", ignoreFocusOut: true });
    if (question === undefined) return;
    const due = await vscode.window.showQuickPick([{ label: "No due time", minutes: 0 }, { label: "In 30 minutes", minutes: 30 }, { label: "In 2 hours", minutes: 120 }, { label: "By tomorrow", minutes: 24 * 60 }], { title: "When is it due?" });
    if (!due) return;
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-inspection-"));
    const patchFile = path.join(directory, `${revision}.diff`);
    fs.writeFileSync(patchFile, patch, "utf8");
    const request: InspectionRequest = { from: me, to: to.id, revision, patchFile, question, dueMinutes: due.minutes };
    const preview = previewLines(request, patch, to);
    const send = await vscode.window.showInformationMessage("Send this inspection request?", { modal: true, detail: preview.join("\n") }, "Send", "Show patch");
    if (send === "Show patch") {
      await vscode.window.showTextDocument(await vscode.workspace.openTextDocument({ language: "diff", content: patch }), { preview: true });
      fs.rmSync(directory, { recursive: true, force: true });
      return;
    }
    if (send !== "Send") { fs.rmSync(directory, { recursive: true, force: true }); return; }
    const result = await this.deps.crane(requestArgs(request, artifactDigest(patch)));
    fs.rmSync(directory, { recursive: true, force: true });
    const envelope = result && parseEnvelope<{ state?: string; message?: { message_id: string; correlation_id: string }; refusal?: { code: string; message: string; next: string } }>(result.stdout);
    if (envelope?.status === "ok" && envelope.data?.message) {
      this.deps.record("network_request_sent", { to: to.id, state: envelope.data.state, files: patchFiles(patch).length });
      void vscode.window.showInformationMessage(`${envelope.summary}${envelope.data.state === "WAITING_FOR_AGENT" ? ". The reviewer is not connected; it reads the request when it is." : ""}`);
    } else {
      void vscode.window.showErrorMessage(`Not sent. ${refusalText(envelope)}`);
    }
    await this.load(true);
  }

  /**
   * Accept a request (take its lease) and open the exact patch through the broker, read-only.
   * @param item the request
   */
  private async inspect(item?: InboxItem): Promise<Held | undefined> {
    const me = this.node();
    if (!item || !me) return undefined;
    const action = reviewerActions(item, me, this.agents.find((agent) => agent.id === me)?.operations ?? []).find((entry) => entry.id === "inspect");
    if (!action?.enabled) { void vscode.window.showWarningMessage(`Cannot inspect ${item.message_id}: ${action?.why ?? "it is not a request for you"}.`); return undefined; }
    const held = await this.accept(item);
    if (!held) return undefined;
    if (!item.subject.artifact_ref) { void vscode.window.showWarningMessage(`${item.message_id} carries no patch.`); return held; }
    const result = await this.deps.crane(artifactArgs(item.subject.artifact_ref, me));
    const envelope = result && parseEnvelope<{ content?: string; digest?: string; refusal?: { code: string; message: string; next: string } }>(result.stdout);
    if (!envelope?.data?.content) { void vscode.window.showErrorMessage(`Could not read the patch. ${refusalText(envelope)}`); return held; }
    const read = artifactDigest(envelope.data.content);
    if (item.subject.digest && read !== item.subject.digest) { void vscode.window.showErrorMessage(`The patch does not match the digest in the request (${read.slice(0, 16)} vs ${item.subject.digest.slice(0, 16)}); do not review it.`); return held; }
    held.digest = read;
    await vscode.window.showTextDocument(await vscode.workspace.openTextDocument({ language: "diff", content: envelope.data.content }), { preview: true, preserveFocus: false });
    void vscode.window.setStatusBarMessage(`Inspecting ${item.message_id}: patch ${read.slice(0, 16)}… (read-only: this node may not edit the checkout)`, 8000);
    return held;
  }

  /** Take or reuse the lease on a request. */
  private async accept(item: InboxItem): Promise<Held | undefined> {
    const known = this.held.get(item.message_id);
    if (known) return known;
    const me = this.node();
    const result = await this.deps.crane(acceptArgs(item.message_id, me));
    const envelope = result && parseEnvelope<{ lease?: { generation: number }; reconcile?: string[]; refusal?: { code: string; message: string; next: string } }>(result.stdout);
    if (!envelope?.data?.lease) { void vscode.window.showErrorMessage(`Could not accept ${item.message_id}. ${refusalText(envelope)}`); return undefined; }
    if (envelope.data.reconcile && envelope.data.reconcile.length) void vscode.window.showWarningMessage(`Before retrying, say whether these effects happened: ${envelope.data.reconcile.join(", ")} ('crane message effect ${item.message_id} reconcile NAME --happened yes|no').`);
    const held: Held = { lease: envelope.data.lease.generation };
    this.held.set(item.message_id, held);
    return held;
  }

  /**
   * Return a finding on a request: changes requested (with what to change), pass, or fail. A pass
   * cites the Flow context, which is fetched through the broker first so the evidence is real.
   * @param item the request
   * @param verdict the verdict, or undefined to choose
   */
  private async answer(item?: InboxItem, verdict?: "changes_requested" | "pass" | "fail"): Promise<void> {
    const me = this.node();
    if (!item || !me) return;
    const action = reviewerActions(item, me, this.agents.find((agent) => agent.id === me)?.operations ?? []).find((entry) => entry.id === (verdict === "changes_requested" ? "requestChanges" : "returnFinding"));
    if (!action?.enabled) { void vscode.window.showWarningMessage(`Cannot answer ${item.message_id}: ${action?.why ?? "it is not a request for you"}.`); return; }
    let held = this.held.get(item.message_id);
    if (!held?.digest) held = await this.inspect(item);
    if (!held?.digest) return;
    const chosen = verdict ?? (await vscode.window.showQuickPick([{ label: "Pass", value: "pass" as const, description: "the patch preserves the behavior" }, { label: "Fail", value: "fail" as const, description: "it cannot be fixed by a revision" }, { label: "Request changes", value: "changes_requested" as const, description: "send it back for one revision" }], { title: `Your finding on ${item.message_id}` }))?.value;
    if (!chosen) return;
    const finding = await vscode.window.showInputBox({ title: chosen === "changes_requested" ? "What should change?" : "Finding (optional for a pass)", prompt: "Separate several findings with ' | '", ignoreFocusOut: true, validateInput: (value) => (chosen !== "pass" && !value.trim() ? "Say what you found" : undefined) });
    if (finding === undefined) return;
    const evidence: string[] = [];
    if (chosen === "pass") {
      if (!held.context) {
        const fetched = await this.deps.crane(contextArgs(item.message_id, me));
        const envelope = fetched && parseEnvelope<{ refusal?: { code: string; message: string; next: string } }>(fetched.stdout);
        if (envelope?.status !== "ok") { void vscode.window.showErrorMessage(`Could not fetch the Flow context. ${refusalText(envelope)}`); return; }
        held.context = true;
        this.deps.output.appendLine(`Flow context for ${item.message_id}: ${envelope.summary}`);
      }
      evidence.push("flow_context");
    }
    const result = await this.deps.crane(replyArgs({ node: me, messageId: item.message_id, verdict: chosen, digest: held.digest, findings: finding.split("|"), evidence, lease: held.lease }));
    const envelope = result && parseEnvelope<{ message_id?: string; refusal?: { code: string; message: string; next: string } }>(result.stdout);
    if (envelope?.status === "ok") {
      this.held.delete(item.message_id);
      this.deps.record("network_result_returned", { verdict: chosen });
      void vscode.window.showInformationMessage(envelope.summary);
    } else {
      void vscode.window.showErrorMessage(`Not returned. ${refusalText(envelope)}`);
    }
    await this.load(true);
  }
}
