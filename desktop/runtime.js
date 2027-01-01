const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { execFileSync } = require("node:child_process");
const { installVersion } = require("./updates");

function dataDirectory(platform = process.platform, env = process.env, home = os.homedir()) {
  if (platform === "win32") return path.join(env.LOCALAPPDATA || path.join(home, "AppData", "Local"), "Landscape");
  if (platform === "darwin") return path.join(home, "Library", "Application Support", "Landscape");
  return path.join(env.XDG_DATA_HOME || path.join(home, ".local", "share"), "landscape");
}

function configureWindows(directory) {
  let current = "";
  try {
    const output = execFileSync("reg.exe", ["query", "HKCU\\Environment", "/v", "Path"], {
      encoding: "utf8",
      windowsHide: true
    });
    current = output.match(/Path\s+REG_(?:EXPAND_)?SZ\s+([^\r\n]*)/i)?.[1]?.trim() || "";
  } catch (error) {
    if (error.status !== 1) throw new Error("Could not read the current-user PATH setting.");
  }
  if (!current.split(";").some((item) => item.toLocaleLowerCase() === directory.toLocaleLowerCase())) {
    const updated = current ? `${directory};${current}` : directory;
    execFileSync("reg.exe", [
      "add", "HKCU\\Environment", "/v", "Path", "/t", "REG_EXPAND_SZ", "/d", updated, "/f"
    ], { windowsHide: true, stdio: "ignore" });
  }
  try {
    execFileSync("reg.exe", ["query", "HKCU\\Environment", "/v", "CRANE_HOME"], {
      windowsHide: true,
      stdio: "ignore"
    });
  } catch (error) {
    if (error.status !== 1) throw new Error("Could not read the current-user CRANE_HOME setting.");
    execFileSync("reg.exe", [
      "add", "HKCU\\Environment", "/v", "CRANE_HOME", "/t", "REG_SZ",
      "/d", process.env.CRANE_HOME, "/f"
    ], { windowsHide: true, stdio: "ignore" });
  }
}

function quoteShell(value) {
  return `'${value.replace(/'/g, "'\\''")}'`;
}

function configureUnix(directory, trust, env = process.env, home = os.homedir()) {
  const shell = path.basename(env.SHELL || "/bin/sh");
  let profile;
  let block;
  if (shell === "fish") {
    profile = path.join(home, ".config", "fish", "conf.d", "landscape.fish");
    block = `fish_add_path ${quoteShell(directory)}\nset -q CRANE_HOME; or set -gx CRANE_HOME ${quoteShell(trust)}\n`;
  } else {
    profile = shell === "zsh"
      ? path.join(env.ZDOTDIR || home, ".zshrc")
      : shell === "bash"
        ? path.join(home, process.platform === "darwin" ? ".bash_profile" : ".bashrc")
        : path.join(home, ".profile");
    block = `export CRANE_HOME="\${CRANE_HOME:-$HOME/.crane-trust}"\ncase ":$PATH:" in *:${quoteShell(directory)}:*) ;; *) export PATH=${quoteShell(directory)}:"$PATH" ;; esac\n`;
    if (trust !== path.join(home, ".crane-trust")) {
      block = `if [ -z "$CRANE_HOME" ]; then export CRANE_HOME=${quoteShell(trust)}; fi\n${block}`;
    }
  }
  fs.mkdirSync(path.dirname(profile), { recursive: true });
  const existing = fs.existsSync(profile) ? fs.readFileSync(profile, "utf8") : "";
  if (!existing.includes(block)) {
    fs.appendFileSync(profile, `\n# Landscape Desktop\n${block}`, { mode: 0o600 });
  }
}

async function installBundledCrane(resourcesPath, dataDir) {
  const bundled = path.join(resourcesPath, "crane");
  const binary = path.join(bundled, process.platform === "win32" ? "crane.exe" : "crane");
  const versionFile = path.join(bundled, "crane-version.txt");
  if (!fs.existsSync(binary) || !fs.existsSync(versionFile)) {
    throw new Error("The bundled Crane CLI is missing. Reinstall Landscape Desktop.");
  }
  const installed = installVersion(binary, fs.readFileSync(versionFile, "utf8").trim(), dataDir);
  const binDirectory = path.join(dataDir, "bin");
  fs.mkdirSync(binDirectory, { recursive: true });
  const trust = process.env.CRANE_HOME || path.join(os.homedir(), ".crane-trust");
  process.env.CRANE_HOME = trust;
  process.env.PATH = `${binDirectory}${path.delimiter}${process.env.PATH || ""}`;
  if (process.platform === "win32") configureWindows(binDirectory);
  else configureUnix(binDirectory, trust);
  return installed;
}

module.exports = { configureUnix, configureWindows, dataDirectory, installBundledCrane };
