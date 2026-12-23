// Launch VS Code with this extension under development and run the editor interaction test
// (anchors.e2e.ts) in a prepared repository: node out/e2e/launch.js REPOSITORY.
// The repository must have Crane set up (see scripts/demo-anchors.sh). VS Code is found through
// VSCODE_EXECUTABLE, else the default per-user install; a fresh profile is used and other
// extensions are disabled. Exit code 0 means every check passed.

import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

/**
 * Find the VS Code executable.
 * @returns path
 */
function executable(): string {
  if (process.env.VSCODE_EXECUTABLE) return process.env.VSCODE_EXECUTABLE;
  if (process.platform === "win32") return path.join(process.env.LOCALAPPDATA ?? "", "Programs", "Microsoft VS Code", "Code.exe");
  if (process.platform === "darwin") return "/Applications/Visual Studio Code.app/Contents/MacOS/Electron";
  return "code";
}

const repository = process.argv[2];
if (!repository || !fs.existsSync(path.join(repository, ".crane"))) {
  console.error("usage: node out/e2e/launch.js REPOSITORY (a repository with Crane set up)");
  process.exit(2);
}
const profile = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-e2e-"));
const result = path.join(profile, "result.json");
const extension = path.resolve(__dirname, "..", "..");
const child = spawnSync(
  executable(),
  [
    `--extensionDevelopmentPath=${extension}`,
    `--extensionTestsPath=${path.join(__dirname, "anchors.e2e.js")}`,
    `--user-data-dir=${path.join(profile, "user")}`,
    `--extensions-dir=${path.join(profile, "extensions")}`,
    "--disable-workspace-trust",
    "--skip-welcome",
    "--skip-release-notes",
    "--new-window",
    repository,
  ],
  { stdio: "inherit", env: { ...process.env, CRANE_E2E_RESULT: result }, timeout: 180_000 },
);
const passed = child.status === 0 && fs.existsSync(result);
console.log(passed ? `editor test passed (${result})` : `editor test failed (exit ${child.status ?? child.signal})`);
process.exit(passed ? 0 : 1);
