const { spawn } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const dataDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-electron-smoke-"));
const executable = require("electron");
// GitHub's headless Linux runner cannot use Electron's setuid sandbox helper.
const args = process.platform === "linux" ? ["--no-sandbox"] : [];
args.push(__dirname, "--smoke-test");
const child = spawn(executable, args, {
  env: { ...process.env, LANDSCAPE_SMOKE_TEST_DATA_DIR: dataDirectory },
  stdio: "inherit",
  windowsHide: true
});

function clean() {
  try {
    fs.rmSync(dataDirectory, { recursive: true, force: true });
  } catch (error) {
    console.error("Could not remove temporary Electron smoke-test data:", error.message);
    process.exitCode = 1;
  }
}

child.once("error", (error) => {
  console.error("Could not start the Electron smoke test:", error.message);
  clean();
  process.exitCode = 1;
});
child.once("exit", (code, signal) => {
  clean();
  if (signal || code !== 0) process.exitCode = code || 1;
});
