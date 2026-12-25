// A real editor test of flow contracts, run inside a VS Code Extension Host by launch.ts (not by
// 'npm test', which has no editor), in a repository prepared by scripts/editor-e2e-contracts.sh:
// the ticket service with EscalationEligibility signed on main, and a checked-out branch that adds
// the MER-184 fast-track route (no SLA check) and a legacy entry point, with the merge gate's result
// recorded on this machine.
//
// Checks, all against the real Crane and the real editor:
//   1. the blocking ESC-02 violation is underlined at handlers.js:23 as an error, with the witness
//      path (6 steps) as related information; the advisory ESC-10 at legacy/escalate.js:7 as a
//      warning;
//   2. the quick fixes are Open source, Run tests and Request owner review; Open source goes to
//      where the path starts (routes.js:6) and Request owner review opens the request text;
//   3. the Flow Contracts panel opens;
//   4. fixing the route and saving recomputes the static rules (post-edit) and the ESC-02 error goes;
//   5. after another commit the remaining result is stale: shown as information with why, never as
//      an error or a pass.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";

/**
 * Wait until a check holds.
 * @param what description for the failure
 * @param check condition
 * @returns resolves when it holds
 */
async function until(what: string, check: () => boolean | Promise<boolean>): Promise<void> {
  const started = Date.now();
  while (!(await check())) {
    if (Date.now() - started > 45_000) throw new Error(`timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

/**
 * The contract diagnostics of a file.
 * @param file absolute path
 * @returns diagnostics
 */
function contractDiagnostics(file: string): vscode.Diagnostic[] {
  return vscode.languages.getDiagnostics(vscode.Uri.file(file)).filter((item) => item.source === "crane contracts");
}

/**
 * Run the test (the Extension Host calls this).
 * @returns resolves when every check passed
 */
export async function run(): Promise<void> {
  try {
    await journey();
  } catch (error) {
    const result = process.env.CRANE_E2E_RESULT;
    if (result) fs.writeFileSync(`${result}.error`, error instanceof Error ? `${error.message}\n${error.stack ?? ""}` : String(error));
    throw error;
  }
}

/**
 * The developer's journey from a red diagnostic to a fixed route.
 * @returns resolves when every check passed
 */
async function journey(): Promise<void> {
  const root = vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
  assert.ok(root, "a workspace is open");
  const extension = vscode.extensions.getExtension("agentscript.foxx");
  assert.ok(extension, "the extension under test is loaded");
  await extension.activate();
  const handlers = path.join(root, "src", "tickets", "handlers.js");
  const legacy = path.join(root, "src", "legacy", "escalate.js");
  const log: string[] = [];

  // 1. The last result, underlined at the earliest actionable place
  await vscode.commands.executeCommand("foxx.contracts.refresh");
  await until("the ESC-02 diagnostic", () => contractDiagnostics(handlers).some((item) => String(item.code).startsWith("ESC-02")));
  const blocking = contractDiagnostics(handlers).find((item) => String(item.code) === "ESC-02 VIOLATION")!;
  assert.equal(blocking.severity, vscode.DiagnosticSeverity.Error, blocking.message);
  assert.equal(blocking.range.start.line, 22, "line 23 of handlers.js: the unguarded unlockLevel call");
  assert.match(blocking.message, /^ESC-02 Required eligibility check missing \[violation, static, blocking\]/);
  assert.match(blocking.message, /Next: Call slaElapsed\(ticketId\) on this route/);
  assert.equal(blocking.relatedInformation?.length, 6, "the witness path, step by step");
  assert.ok(blocking.relatedInformation![0].location.uri.fsPath.endsWith(path.join("src", "tickets", "routes.js")));
  const advisory = contractDiagnostics(legacy).find((item) => String(item.code) === "ESC-10 VIOLATION");
  assert.ok(advisory, "the advisory ESC-10 diagnostic");
  assert.equal(advisory.severity, vscode.DiagnosticSeverity.Warning);
  assert.equal(advisory.range.start.line, 6, "line 7 of legacy/escalate.js: the call that leaves src/legacy");
  log.push(`diagnostics: ${blocking.code} error at handlers.js:23, ${advisory.code} warning at escalate.js:7`);

  // 2. The quick fixes
  const document = await vscode.workspace.openTextDocument(handlers);
  await vscode.window.showTextDocument(document);
  // VS Code cancels a code-action request when the set of providers changes (built-in extensions
  // still loading after startup); the light bulb asks again, and so does this test
  let actions: vscode.CodeAction[] = [];
  await until("the contract quick fixes", async () => {
    try {
      actions = (await vscode.commands.executeCommand<vscode.CodeAction[]>("vscode.executeCodeActionProvider", document.uri, blocking.range)) ?? [];
    } catch {
      actions = []; // cancelled: ask again
    }
    return actions.some((action) => action.title.startsWith("ESC-02"));
  });
  const titles = actions.map((action) => action.title).filter((title) => title.startsWith("ESC-02"));
  assert.deepEqual(titles, ["ESC-02: Open source: src/tickets/routes.js:6 (where the path starts)", "ESC-02: Run EscalationEligibility tests", "ESC-02: Request owner review"], `all actions: ${actions.map((action) => action.title).join(" | ")}`);
  const open = actions.find((action) => action.title.startsWith("ESC-02: Open source"))!;
  await vscode.commands.executeCommand(open.command!.command, ...(open.command!.arguments ?? []));
  await until("routes.js to open", () => vscode.window.activeTextEditor?.document.uri.fsPath.endsWith(path.join("src", "tickets", "routes.js")) === true);
  assert.equal(vscode.window.activeTextEditor!.selection.active.line, 5);
  const review = actions.find((action) => action.title === "ESC-02: Request owner review")!;
  await vscode.commands.executeCommand(review.command!.command, ...(review.command!.arguments ?? []));
  await until("the review request", () => vscode.workspace.textDocuments.some((item) => item.languageId === "markdown" && item.getText().includes("Owner review requested for revision")));
  const request = vscode.workspace.textDocuments.find((item) => item.getText().includes("Owner review requested"))!.getText();
  assert.match(request, /An agent cannot grant either/);
  log.push(`quick fixes: ${titles.join(" | ")}`);

  // 3. The panel opens
  await vscode.commands.executeCommand("foxx.contracts.openPanel");
  await until("the Flow Contracts panel", () => vscode.window.tabGroups.all.some((group) => group.tabs.some((tab) => tab.label === "Landscape Flow Contracts")));
  log.push("panel: Landscape Flow Contracts opened");

  // 4. Fix the route and save: post-edit recompute clears the blocking error
  const editor = await vscode.window.showTextDocument(await vscode.workspace.openTextDocument(handlers));
  const text = editor.document.getText();
  const anchor = '  if (!isNextLevel(ticketId, level)) return deny("wrong_level");\n  return unlockLevel(ticketId, level);\n}\n\nmodule.exports';
  assert.ok(text.includes(anchor), "the fast-track route as the fixture wrote it");
  const fixed = text.replace(anchor, '  if (!slaElapsed(ticketId)) return deny("sla_not_elapsed");\n' + anchor);
  await editor.edit((builder) => builder.replace(new vscode.Range(editor.document.positionAt(0), editor.document.positionAt(text.length)), fixed));
  await editor.document.save();
  await until("the ESC-02 error to clear after the save", () => !contractDiagnostics(handlers).some((item) => String(item.code) === "ESC-02 VIOLATION"));
  assert.ok(contractDiagnostics(legacy).some((item) => String(item.code) === "ESC-10 VIOLATION"), "the advisory one remains");
  log.push("post-edit: ESC-02 cleared after saving the fixed route; ESC-10 remains");

  // 5. Commit something else: the remaining result is stale, information only
  execFileSync("git", ["add", "-A"], { cwd: root });
  execFileSync("git", ["commit", "-qm", "guard the fast-track route"], { cwd: root });
  await vscode.commands.executeCommand("foxx.contracts.refresh");
  await until("the stale marking", () => contractDiagnostics(legacy).some((item) => item.message.startsWith("Stale result:")));
  const stale = contractDiagnostics(legacy).find((item) => item.message.startsWith("Stale result:"))!;
  assert.equal(stale.severity, vscode.DiagnosticSeverity.Information);
  log.push(`stale: ${stale.message.split("\n")[0]}`);

  const result = process.env.CRANE_E2E_RESULT;
  if (result) fs.writeFileSync(result, JSON.stringify({ passed: true, log }, null, 2));
}
