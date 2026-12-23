// A real editor interaction test of semantic anchors, run inside a VS Code Extension Host by
// launch.ts (not by 'npm test', which has no editor). It opens the MER-184 fixture, runs
// "Landscape: Attach meaning" on the cursor with scripted answers to its prompts, checks the saved
// draft and that the source file is untouched, approves it with the Crane CLI as a person would,
// and reads the hover of the anchored method, then the hover of an unsaved edit (a preview).

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";

const MEANING = "Use createdAt for the SLA clock. Updating a ticket must never restart it.";

/**
 * The text of hovers.
 * @param hovers hovers from the hover providers
 * @returns their Markdown joined
 */
function hoverText(hovers: vscode.Hover[]): string {
  return hovers.flatMap((hover) => hover.contents.map((content) => (typeof content === "string" ? content : (content as vscode.MarkdownString).value))).join("\n");
}

/**
 * Run the test (the Extension Host calls this).
 * @returns resolves when every check passed
 */
export async function run(): Promise<void> {
  const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  assert.ok(root, "a workspace is open");
  const extension = vscode.extensions.getExtension("agentscript.foxx");
  assert.ok(extension, "the extension under test is loaded");
  await extension.activate();
  const file = vscode.Uri.file(path.join(root, "src", "escalation", "EscalationService.ts"));
  const before = fs.readFileSync(file.fsPath, "utf8");
  const editor = await vscode.window.showTextDocument(file);
  editor.selection = new vscode.Selection(8, 4, 8, 4);

  // Scripted answers; every prompt the command shows is recorded
  const prompts: string[] = [];
  const window = vscode.window as unknown as Record<string, unknown>;
  const original = { input: window.showInputBox, pick: window.showQuickPick, info: window.showInformationMessage, create: window.createQuickPick };
  const inputs = [MEANING, "Eligibility"];
  window.showInputBox = async (options: vscode.InputBoxOptions) => {
    prompts.push(`input: ${options.prompt}`);
    return inputs.shift();
  };
  window.showQuickPick = async (items: readonly (vscode.QuickPickItem | string)[], options: vscode.QuickPickOptions) => {
    prompts.push(`pick: ${options.title}`);
    const list = await items;
    if (options.title === "What should it do?") return list.find((item) => typeof item !== "string" && item.label === "Guidance");
    return list.find((item) => item === "Review the draft") ?? list[0];
  };
  let modal = "";
  window.showInformationMessage = async (message: string, ...rest: unknown[]) => {
    const options = rest[0] as vscode.MessageOptions | undefined;
    if (options && typeof options === "object" && options.modal) {
      modal = `${message}\n${options.detail ?? ""}`;
      return "Save draft";
    }
    return undefined;
  };
  window.createQuickPick = () => {
    // The breadcrumb: accept the first (smallest) entity as a person pressing Enter would
    const handlers: Record<string, (value?: unknown) => void> = {};
    const pick = {
      items: [] as (vscode.QuickPickItem & { level: number })[],
      selectedItems: [] as unknown[],
      activeItems: [] as unknown[],
      title: "",
      placeholder: "",
      onDidChangeActive: (handler: (value?: unknown) => void) => (handlers.active = handler),
      onDidAccept: (handler: () => void) => (handlers.accept = handler),
      onDidHide: (handler: () => void) => (handlers.hide = handler),
      show: () => {
        prompts.push(`breadcrumb: ${pick.items.map((item) => item.label).join(" > ")}`);
        pick.activeItems = [pick.items[0]];
        pick.selectedItems = [pick.items[0]];
        setTimeout(() => handlers.accept?.(), 10);
      },
      dispose: () => undefined,
    };
    return pick;
  };
  let id: unknown;
  try {
    id = await vscode.commands.executeCommand("foxx.attachMeaning");
  } finally {
    Object.assign(window, { showInputBox: original.input, showQuickPick: original.pick, showInformationMessage: original.info, createQuickPick: original.create });
  }
  assert.equal(id, "a-1", `the draft was saved; prompts: ${prompts.join(" | ")}`);
  assert.ok(prompts.includes("input: What should someone changing this know?"), prompts.join(" | "));
  assert.ok(prompts.some((prompt) => prompt.startsWith("breadcrumb: method EscalationService.canEscalate > class EscalationService")), prompts.join(" | "));
  assert.ok(modal.includes("Scope: method EscalationService.canEscalate") && modal.includes("The source file is not changed."), modal);
  assert.ok(fs.existsSync(path.join(root, ".crane", "drafts", "anchors", "a-1.json")), "the draft file exists");
  assert.equal(fs.readFileSync(file.fsPath, "utf8"), before, "the source file is untouched");

  // A person approves it with the CLI; the hover shows the reviewed meaning and the access
  const crane = process.env.CRANE_E2E_BINARY ?? "crane";
  execFileSync(crane, ["anchor", "review", "a-1", "approve", "--reason", "editor test"], { cwd: root });
  await vscode.commands.executeCommand("foxx.anchors.refresh");
  const hover = hoverText(await vscode.commands.executeCommand<vscode.Hover[]>("vscode.executeHoverProvider", file, new vscode.Position(8, 6)));
  assert.ok(hover.includes(MEANING) && hover.includes("| Access | Edit allowed |") && hover.includes("| Review | Current at"), hover);
  assert.ok(hover.includes("[Preview agent context](command:foxx.anchors.previewContext"), hover);

  // An unsaved edit: the hover is a preview, stale, and never signed
  const line = editor.document.lineAt(10);
  const column = line.text.indexOf("createdAt");
  await editor.edit((edit) => edit.replace(new vscode.Range(10, column, 10, column + "createdAt".length), "updatedAt"));
  const preview = hoverText(await vscode.commands.executeCommand<vscode.Hover[]>("vscode.executeHoverProvider", file, new vscode.Position(8, 6)));
  assert.ok(preview.includes("Stale (BODY_CHANGED)") && preview.includes("Preview of unsaved changes"), preview);
  await vscode.commands.executeCommand("workbench.action.files.revert");
  assert.equal(fs.readFileSync(file.fsPath, "utf8"), before, "the unsaved edit never reached the file");

  const result = process.env.CRANE_E2E_RESULT;
  if (result) fs.writeFileSync(result, JSON.stringify({ passed: true, prompts, hover }, null, 2));
}
