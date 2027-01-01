const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { pipeline } = require("node:stream/promises");
const { Readable } = require("node:stream");
const extractZip = require("extract-zip");
const tar = require("tar");
const Database = require("better-sqlite3");

const RELEASE_API = "https://api.github.com/repos/Landscape-Of-Agents/Landscape/releases/latest";

function parseVersion(value) {
  const match = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(value);
  if (!match) throw new Error("Invalid stable Crane version.");
  return match.slice(1).map(Number);
}

function compareVersions(left, right) {
  const a = parseVersion(left);
  const b = parseVersion(right);
  for (let index = 0; index < a.length; index += 1) {
    if (a[index] !== b[index]) return a[index] - b[index];
  }
  return 0;
}

function installVersion(source, release, dataDir) {
  parseVersion(release);
  const name = process.platform === "win32" ? "crane.exe" : "crane";
  const directory = path.join(dataDir, "bin");
  const target = path.join(directory, name);
  fs.mkdirSync(directory, { recursive: true });
  const database = new Database(path.join(dataDir, "installation.sqlite3"));
  try {
    database.exec("CREATE TABLE IF NOT EXISTS installed(id INTEGER PRIMARY KEY, version TEXT)");
    const transaction = database.transaction(() => {
      const current = database.prepare("SELECT version FROM installed WHERE id=1").get();
      if (current && fs.existsSync(target) && compareVersions(current.version, release) >= 0) {
        return current.version;
      }
      const staging = path.join(directory, `.crane-${process.pid}-${crypto.randomBytes(6).toString("hex")}`);
      try {
        fs.copyFileSync(source, staging);
        fs.chmodSync(staging, 0o755);
        fs.renameSync(staging, target);
        database.prepare("INSERT OR REPLACE INTO installed VALUES(1,?)").run(release);
      } finally {
        if (fs.existsSync(staging)) fs.rmSync(staging);
      }
      return release;
    });
    return transaction();
  } finally {
    database.close();
  }
}

function releasePlatform() {
  if (process.platform === "win32") return "windows";
  if (process.platform === "darwin") return process.arch === "arm64" ? "macos-apple-silicon" : "macos-intel";
  return "linux";
}

async function updateCrane(installed, dataDir) {
  const response = await fetch(RELEASE_API, { signal: AbortSignal.timeout(10_000) });
  if (!response.ok) throw new Error("Could not check for Crane updates.");
  const release = await response.json();
  const tag = release.tag_name;
  if (release.prerelease || release.draft || compareVersions(tag, installed) <= 0) return installed;
  const stem = `crane-${tag.replace(/^v/, "")}-${releasePlatform()}`;
  const extension = process.platform === "win32" ? ".zip" : ".tar.gz";
  const asset = release.assets.find((item) => item.name === `${stem}${extension}`);
  if (!asset || !/^sha256:[0-9a-f]{64}$/.test(asset.digest || "")) {
    throw new Error("The Crane release is missing a verifiable platform archive.");
  }

  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-crane-"));
  const archive = path.join(temporary, asset.name);
  try {
    const download = await fetch(asset.browser_download_url, {
      signal: AbortSignal.timeout(60_000),
      redirect: "follow"
    });
    if (!download.ok || !download.body) throw new Error("Could not download the Crane update.");
    const hash = crypto.createHash("sha256");
    let size = 0;
    const limit = 256 * 1024 * 1024;
    const source = Readable.fromWeb(download.body);
    source.on("data", (chunk) => {
      size += chunk.length;
      if (size > limit) source.destroy(new Error("Unexpected Crane archive size."));
      else hash.update(chunk);
    });
    await pipeline(source, fs.createWriteStream(archive, { flags: "wx" }));
    if (`sha256:${hash.digest("hex")}` !== asset.digest) {
      throw new Error("Crane archive verification failed.");
    }

    const member = `${stem}/${process.platform === "win32" ? "crane.exe" : "crane"}`;
    const unpacked = path.join(temporary, "unpacked");
    fs.mkdirSync(unpacked);
    if (process.platform === "win32") {
      await extractZip(archive, { dir: unpacked });
    } else {
      await tar.x({
        file: archive,
        cwd: unpacked,
        filter: (entry) => entry === member,
        strict: true
      });
    }
    const binary = path.join(unpacked, member);
    if (!fs.existsSync(binary) || !fs.statSync(binary).isFile()) {
      throw new Error("The Crane archive did not contain its expected executable.");
    }
    return installVersion(binary, tag, dataDir);
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
}

module.exports = { compareVersions, installVersion, parseVersion, updateCrane };
