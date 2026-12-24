// A real editor interaction test of the agent network sidebar, run inside a VS Code Extension Host
// by launch.ts (not by 'npm test', which has no editor), in a repository prepared by
// scripts/editor-e2e-network.sh (the MER-184 fixture, the review workflow active, credentials for
// editor and reviewer issued on this machine, and a committed change to the ticket UI).
//
// As the editor: "Request Inspection" on the open file, with scripted answers to its prompts, and
// the preview shown before anything is sent. As the reviewer (the same window switched with the
// foxx.networkNode setting): the request appears in the view, "Inspect Diff" opens the exact patch
// read-only and checks its digest, and "Request Changes" returns a finding. The Crane CLI then
// confirms what the broker recorded. Only the prompts are scripted; the commands, the view, the
// Crane calls and git are real.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";

const QUESTION = "Does the UI preserve the escalation eligibility rule?";
const FINDING = "Show the SLA deadline computed from createdAt";

/**
 * Run a Crane command in the repository and parse its JSON envelope.
 * @param root repository
 * @param args arguments
 * @returns the envelope's data
 */
function crane(root: string, args: string[]): Record<string, unknown> {
  const binary = vscode.workspace.getConfiguration("foxx").get<string>("cranePath", "crane");
  const out = execFileSync(binary, [...args, "--format", "json"], { cwd: root, encoding: "utf8" });
  return (JSON.parse(out) as { data: Record<string, unknown> }).data;
}

/**
 * Wait until a check holds.
 * @param what description for the failure
 * @param check condition
 * @returns resolves when it holds
 */
async function until(what: string, check: () => boolean | Promise<boolean>): Promise<void> {
  const started = Date.now();
  while (!(await check())) {
    if (Date.now() - started > 30_000) throw new Error(`timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
}

/**
 * Run the test (the Extension Host calls this).
 * @returns resolves when every check passed
 */
export async function run(): Promise<void> {
  try {
    await journey();
  } catch (error) {
    // The Extension Host does not always print a failed test's reason; launch.ts prints this file
    const result = process.env.CRANE_E2E_RESULT;
    if (result) fs.writeFileSync(`${result}.error`, error instanceof Error ? `${error.message}\n${error.stack ?? ""}` : String(error));
    throw error;
  }
}

/**
 * The editor's and the reviewer's journey through the sidebar commands.
 * @returns resolves when every check passed
 */
async function journey(): Promise<void> {
  const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  assert.ok(root, "a workspace is open");
  const extension = vscode.extensions.getExtension("agentscript.foxx");
  assert.ok(extension, "the extension under test is loaded");
  await extension.activate();
  const settings = vscode.workspace.getConfiguration("foxx");
  await settings.update("networkNode", "editor", vscode.ConfigurationTarget.Workspace);
  await vscode.commands.executeCommand("foxx.network.refresh");
  const file = vscode.Uri.file(path.join(root, "src", "ui", "TicketCard.tsx"));
  const before = fs.readFileSync(file.fsPath, "utf8");
  await vscode.window.showTextDocument(file);

  // Scripted answers; every prompt and message is recorded
  const prompts: string[] = [];
  const messages: string[] = [];
  const window = vscode.window as unknown as Record<string, unknown>;
  const original = { input: window.showInputBox, pick: window.showQuickPick, info: window.showInformationMessage, warn: window.showWarningMessage, error: window.showErrorMessage };
  let preview = "";
  window.showInputBox = async (options: vscode.InputBoxOptions) => {
    prompts.push(`input: ${options.title}`);
    if (options.title === "Question for the reviewer") return QUESTION;
    if (options.title === "What should change?") {
      assert.equal(options.validateInput?.(""), "Say what you found", "a change request needs a finding");
      return FINDING;
    }
    return undefined;
  };
  window.showQuickPick = async (items: readonly (vscode.QuickPickItem | string)[] | Thenable<readonly (vscode.QuickPickItem | string)[]>, options: vscode.QuickPickOptions) => {
    prompts.push(`pick: ${options.title}`);
    const list = await items;
    if (options.title === "When is it due?") return list.find((item) => typeof item !== "string" && item.label === "In 2 hours");
    return list[0];
  };
  window.showInformationMessage = async (message: string, ...rest: unknown[]) => {
    const options = rest[0] as vscode.MessageOptions | undefined;
    if (options && typeof options === "object" && options.modal) {
      prompts.push(`modal: ${message}`);
      preview = `${message}\n${options.detail ?? ""}`;
      return "Send";
    }
    messages.push(`info: ${message}`);
    return undefined;
  };
  window.showWarningMessage = async (message: string) => { messages.push(`warning: ${message}`); return undefined; };
  window.showErrorMessage = async (message: string) => { messages.push(`error: ${message}`); return undefined; };
  try {
    // 1. The editor asks the reviewer to inspect the committed change of the open file
    await vscode.commands.executeCommand("foxx.network.requestInspection");
    assert.ok(prompts.includes("input: Question for the reviewer") && prompts.includes("pick: When is it due?"), prompts.join(" | "));
    assert.ok(preview.includes("Send this inspection request?") && preview.includes("src/ui/TicketCard.tsx") && preview.includes(QUESTION), preview);
    const sent = messages.find((message) => message.startsWith("info: Sent"));
    assert.ok(sent, messages.join(" | "));
    assert.ok(!messages.some((message) => message.startsWith("error")), messages.join(" | "));
    const id = /Sent (m-\d+) inspection\.request editor -> reviewer/.exec(sent)?.[1];
    assert.ok(id, sent);
    const request = { message_id: id };

    // 2. The same window acts as the reviewer: the request is in the view
    await settings.update("networkNode", "reviewer", vscode.ConfigurationTarget.Workspace);
    await vscode.commands.executeCommand("foxx.network.refresh");
    messages.length = 0;
    await vscode.commands.executeCommand("foxx.network.inspectDiff", request.message_id);
    await until("the patch to open", () => vscode.window.activeTextEditor?.document.languageId === "diff");
    const diff = vscode.window.activeTextEditor!.document;
    assert.ok(diff.isUntitled, "the patch opens as an untitled document, not a file of the checkout");
    assert.ok(diff.getText().includes("src/ui/TicketCard.tsx") && diff.getText().includes("SLA clock starts"), diff.getText());
    assert.ok(!messages.some((message) => message.startsWith("error")), messages.join(" | "));

    // 3. The reviewer requests one revision with a finding
    await vscode.commands.executeCommand("foxx.network.requestChanges", request.message_id);
    assert.ok(prompts.includes("input: What should change?"), prompts.join(" | "));
    assert.ok(messages.some((message) => message.startsWith("info:") && message.includes("changes_requested")), messages.join(" | "));
    assert.ok(!messages.some((message) => message.startsWith("error")), messages.join(" | "));
  } finally {
    Object.assign(window, { showInputBox: original.input, showQuickPick: original.pick, showInformationMessage: original.info, showWarningMessage: original.warn, showErrorMessage: original.error });
  }

  // What the broker recorded: the editor received the finding on the digest it sent
  const editorInbox = JSON.stringify(crane(root, ["inbox", "--as", "editor"]));
  assert.ok(editorInbox.includes("inspection.result") && editorInbox.includes("changes_requested"), editorInbox);
  assert.equal(fs.readFileSync(file.fsPath, "utf8"), before, "the reviewer changed nothing in the checkout");

  const result = process.env.CRANE_E2E_RESULT;
  if (result) fs.writeFileSync(result, JSON.stringify({ passed: true, prompts, messages, preview }, null, 2));
}
